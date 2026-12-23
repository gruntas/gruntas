//! `gruntas cluster`: sharing this machine with a cluster of the workspace
//! (the clusters spec, D9–D16, D25, R-CLU-7 – R-CLU-11).
//!
//! - `cluster` / `list`: each cluster the person can use, its machines and
//!   how many have room; their own machines in no cluster read `Private —
//!   only you`.
//! - `show <c>`: its machines, their owners and states.
//! - `join <c>` / `leave <c>`: this machine in or out, as a cluster record
//!   signed by this device and kept here (`sharing`), so a registry row can
//!   neither add it nor take it out. `--account` (repeatable) and `--slots`
//!   answer the questions a person is asked at a terminal.
//! - On Business, `create`, `add-person` and `remove-person`: people-list
//!   entries an admin's device signs. Free and Pro are refused with
//!   `NAMED_ON_BUSINESS`.
//!
//! Plus `gruntas instance share <name> on|off`, `gruntas connect …
//! --shareable` (`providers`) and `gruntas server teammates`, which
//! mark instances and set the cap through the same rules.
//!
//! The people list is read verified against the device lists this machine
//! holds, from the pin a code gave it (CL02's) when there is one. A
//! teammate's machine shows once this device holds their device list to
//! verify its record by, with its name and room from their announcements
//! (CL05).

use super::Ctx;
use super::synced::{Keys, keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Client, Error, fail};
use gruntas_client::cluster::{Record, SignedRecord, State as RecordState};
use gruntas_client::device_chain::{Head, Kind};
use gruntas_client::e2e::DeviceId;
use gruntas_client::people_list::{
    Change, DEFAULT_CLUSTER, PeopleList, SignedEntry, Signer, check_cluster,
};
use gruntas_client::presence::Announcement;
use gruntas_harness::instances::{Registry, Resolved};
use gruntas_harness::sync::sharing::{self, Sharing, view};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// This machine and the workspace its key is for.
struct Here {
    k: Keys,
    api: Client,
    ws: String,
    ws_name: String,
    plan: String,
    home: PathBuf,
}

fn here(ctx: &Ctx, what: &str) -> Result<Here, Error> {
    here_within(ctx, what, None)
}

/// `here`, each registry call given up after `within` when one is given.
fn here_within(ctx: &Ctx, what: &str, within: Option<std::time::Duration>) -> Result<Here, Error> {
    let k = keys(ctx)?;
    let api = signed(ctx, &k, what)?;
    let api = match within {
        Some(d) => api.deadline(d),
        None => api,
    };
    let key = api.verify_key()?;
    if key.workspace.is_empty() {
        return Err(
            Problem::new("no_workspace", format!("{what} needs a key to a workspace"))
                .fix("Sign in", "gruntas login")
                .into(),
        );
    }
    let ws_name = if key.workspace_name.is_empty() {
        key.workspace.clone()
    } else {
        super::sync::printable(&key.workspace_name)
    };
    Ok(Here {
        k,
        api,
        ws: key.workspace,
        ws_name,
        plan: key.plan,
        home: super::chain::home(ctx)?,
    })
}

impl Here {
    fn me(&self) -> [u8; 32] {
        self.k.chain.root()
    }

    fn machine_name(&self, id: DeviceId) -> Option<String> {
        self.k
            .chain
            .devices()
            .iter()
            .find(|d| d.id() == id)
            .map(|d| super::sync::printable(&d.name))
    }

    fn this_machine(&self) -> String {
        self.machine_name(self.k.device)
            .unwrap_or_else(|| "this machine".into())
    }

    fn label(&self, cluster: &str) -> String {
        view::label(&self.ws_name, cluster)
    }

    /// The people list, verified against the device lists held here from
    /// the pin when there is one; none when it can't be.
    fn people(&self) -> Option<PeopleList> {
        let served = self.api.people_list(&self.ws).ok()?;
        let entries = served
            .entries
            .iter()
            .map(|e| SignedEntry::from_parts(e.bytes.clone(), &e.signature))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        PeopleList::verify(
            &entries,
            pin(&self.home, &self.ws),
            std::slice::from_ref(&self.k.chain),
            &self.ws,
        )
        .ok()
    }

    /// The named clusters as the registry knows them; none from one that
    /// knows none.
    fn named(&self) -> Result<Vec<gruntas_api::clusters::Named>, Error> {
        match self.api.named_clusters(&self.ws) {
            Err(e) if e.status == 404 => Ok(Vec::new()),
            other => other,
        }
    }

    /// The newest record of each machine and cluster the registry serves,
    /// kept when it is this person's and verifies against their device
    /// list. A teammate's machine shows once this device holds their
    /// device list to verify it by (CL05): until then, none.
    fn records(&self) -> Result<Vec<Record>, Error> {
        let served = match self.api.cluster_records(&self.ws) {
            Err(e) if e.status == 404 => Vec::new(),
            other => other?,
        };
        Ok(served
            .into_iter()
            .filter_map(|s| SignedRecord::from_parts(s.bytes, &s.signature).ok())
            .filter_map(|s| match Record::decode(&s.bytes) {
                Ok(r) if r.owner == self.me() => s.verify(&self.k.chain).ok(),
                _ => None,
            })
            .collect())
    }

    /// This person's machines' announcements, by device.
    fn announced(&self) -> Vec<(DeviceId, bool, Announcement)> {
        let presences = self.api.list_presences().unwrap_or_default();
        presences
            .into_iter()
            .filter_map(|p| {
                let d = DeviceId::parse(&p.device)?;
                let a = gruntas_client::presence::open(&p.sealed, &d, &self.k.user, &self.k.chain)
                    .ok()?;
                Some((d, p.online, a))
            })
            .collect()
    }
}

/// The people-list head this machine pinned for `ws` (`gruntas workspace
/// join`, CL02); none until it has one, and the list is then read from its
/// first entry.
fn pin(_home: &Path, _ws: &str) -> Option<Head> {
    None
}

/// The clusters the person can use: `default`, and each named cluster the
/// verified people list puts them in.
fn usable(
    h: &Here,
    people: Option<&PeopleList>,
    named: &[gruntas_api::clusters::Named],
) -> Vec<(String, bool)> {
    let mut out = vec![(DEFAULT_CLUSTER.to_string(), false)];
    out.extend(
        named
            .iter()
            .filter(|n| people.is_some_and(|p| p.in_cluster(&h.me(), &n.name)))
            .map(|n| (n.name.clone(), n.frozen)),
    );
    out
}

fn views(h: &Here) -> Result<(Vec<view::Cluster>, Vec<String>), Error> {
    let people = h.people();
    let named = h.named()?;
    let records = h.records()?;
    let announced = h.announced();
    let me = h.me();
    let machine = |r: &Record| -> view::Machine {
        if r.owner == me {
            let state = match announced.iter().find(|(d, ..)| *d == r.machine) {
                Some((_, false, _)) => view::State::Offline,
                Some((_, true, a)) => a.teammates.as_ref().map_or(
                    view::State::Online {
                        in_use: 0,
                        total: 0,
                    },
                    |t| view::State::Online {
                        in_use: t.slots.in_use,
                        total: t.slots.total,
                    },
                ),
                None => view::State::Shared,
            };
            return view::Machine {
                name: h
                    .machine_name(r.machine)
                    .unwrap_or_else(|| short(r.machine)),
                owner: "you".into(),
                state,
            };
        }
        let owner = people
            .as_ref()
            .and_then(|p| p.person(&r.owner))
            .map_or_else(|| "a teammate".into(), |p| super::sync::printable(&p.name));
        view::Machine {
            name: short(r.machine),
            owner,
            state: view::State::Shared,
        }
    };
    let clusters = usable(h, people.as_ref(), &named)
        .into_iter()
        .map(|(name, frozen)| view::Cluster {
            machines: records
                .iter()
                .filter(|r| r.cluster == name && r.state == RecordState::In)
                .map(machine)
                .collect(),
            name,
            frozen,
        })
        .collect();
    let private =
        h.k.chain
            .devices()
            .iter()
            .filter(|d| {
                d.kind == Kind::Device
                    && !records
                        .iter()
                        .any(|r| r.machine == d.id() && r.state == RecordState::In)
            })
            .map(|d| super::sync::printable(&d.name))
            .collect();
    Ok((clusters, private))
}

/// A machine no name is known for, by its device id.
fn short(id: DeviceId) -> String {
    format!("machine {}", &id.to_string()[..8])
}

fn cluster_json(h: &Here, c: &view::Cluster) -> Value {
    let machines: Vec<Value> = c
        .machines
        .iter()
        .map(|m| {
            let (state, slots) = match m.state {
                view::State::Online { in_use, total } => ("online", json!({"inUse": in_use, "total": total})),
                view::State::Offline => ("offline", Value::Null),
                view::State::Shared => ("shared", Value::Null),
            };
            json!({"name": m.name, "owner": m.owner, "state": state, "teammateSlots": slots, "room": m.room()})
        })
        .collect();
    let label = if c.name == DEFAULT_CLUSTER {
        Some(h.label(&c.name))
    } else {
        None
    };
    json!({"name": c.name, "label": label, "frozen": c.frozen, "why": c.frozen.then(|| view::frozen(&c.name, &h.ws_name, &h.plan)), "machines": machines})
}

/// `gruntas cluster` and `gruntas cluster list`.
pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    let h = here(ctx, "gruntas cluster")?;
    let (clusters, private) = views(&h)?;
    if ctx.format == Format::Human {
        let _ = write!(
            ctx.io.stdout,
            "{}",
            view::list(&h.ws_name, &h.plan, &clusters, &private)
        );
        return Ok(());
    }
    let rows: Vec<Value> = clusters.iter().map(|c| cluster_json(&h, c)).collect();
    ctx.emit(&json!({"workspace": h.ws, "workspaceName": h.ws_name, "plan": h.plan, "clusters": rows, "private": private}).to_string())
}

/// `gruntas cluster show <c>`.
pub(super) fn show(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let c = one(args, "cluster show")?;
    let h = here(ctx, "gruntas cluster show")?;
    let (clusters, _) = views(&h)?;
    let Some(found) = clusters.iter().find(|x| x.name == c) else {
        return Err(fail("not_a_cluster_you_are_in", view::not_yours(&c)));
    };
    if ctx.format == Format::Human {
        let _ = write!(ctx.io.stdout, "{}", view::show(&h.ws_name, &h.plan, found));
        return Ok(());
    }
    ctx.emit(&cluster_json(&h, found).to_string())
}

/// The cluster `typed` names, `<name>` or `<workspace>/<name>`, as a
/// Project record holds it: `<workspace id>/<name>` (the projects spec,
/// D22), and how a line names it (`design in Acme`). A name alone, or one
/// qualified by the workspace this machine's key is for (by its id or its
/// name), is in that workspace, and must be one the person can use there:
/// `default`, or a named cluster the people list puts them in. One
/// qualified by another workspace, or with no registry to ask within a few
/// seconds, is taken as spelt, and the line says it was not checked:
/// placement narrows by it only from a repository of a workspace with
/// that id.
pub(super) fn qualified(ctx: &Ctx, typed: &str) -> Result<(String, String), Error> {
    let typed = typed.trim();
    let (workspace, name) = match typed.split_once('/') {
        Some((ws, name)) => (Some(ws.trim()), name.trim()),
        None => (None, typed),
    };
    let spelt = !name.is_empty()
        && workspace.is_none_or(|ws| !ws.is_empty() && !ws.contains('/'))
        && (name == DEFAULT_CLUSTER || check_cluster(name).is_ok());
    if !spelt {
        return Err(fail(
            "bad_argument",
            format!(
                "{typed:?} names no cluster. Name one with gruntas project set cluster <name>, or <workspace>/<name>, and gruntas cluster lists yours"
            ),
        ));
    }
    let what = "gruntas project set cluster <name>";
    let unchecked = |ws: &str, why: &str| {
        Ok((
            format!("{ws}/{name}"),
            format!("{name} in workspace {ws} (not checked: {why})"),
        ))
    };
    let why = |e: &Error| {
        Some(e.fix())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| e.code().to_string())
    };
    let h = match workspace {
        Some(ws) => match here_within(ctx, what, Some(std::time::Duration::from_secs(5))) {
            Ok(h) => h,
            Err(e) => return unchecked(ws, &why(&e)),
        },
        None => here(ctx, what)?,
    };
    if let Some(ws) = workspace
        .filter(|ws| !ws.eq_ignore_ascii_case(&h.ws) && !ws.eq_ignore_ascii_case(&h.ws_name))
    {
        return unchecked(ws, &format!("this machine's key is for {}", h.ws_name));
    }
    // A named cluster is checked against the verified people list; one
    // that can't be read leaves it unchecked, never refused.
    if name != DEFAULT_CLUSTER {
        let named = match h.named() {
            Ok(n) => n,
            Err(e) => return unchecked(&h.ws, &why(&e)),
        };
        let Some(people) = h.people() else {
            return unchecked(&h.ws, "the workspace's people list could not be read");
        };
        if !usable(&h, Some(&people), &named)
            .iter()
            .any(|(c, _)| c == name)
        {
            return Err(fail("not_a_cluster_you_are_in", view::not_yours(name)));
        }
    }
    Ok((
        format!("{}/{name}", h.ws),
        format!("{name} in {}", h.ws_name),
    ))
}

fn one(args: &[String], what: &str) -> Result<String, Error> {
    match args {
        [c] => Ok(c.trim().to_string()),
        [] => Err(Problem::new("missing_argument", "Name the cluster")
            .fix("Like this", format!("gruntas {what} default"))
            .into()),
        _ => Err(fail(
            "unexpected_argument",
            format!(
                "gruntas {what} takes one cluster, and got {:?}",
                args.join(" ")
            ),
        )),
    }
}

/// A cluster this machine may join or leave: `default`, or on Business a
/// named one the person is in and that is not frozen.
fn joinable(h: &Here, c: &str) -> Result<(), Error> {
    if c == DEFAULT_CLUSTER {
        return Ok(());
    }
    check_cluster(c).map_err(|_| fail("not_a_cluster_you_are_in", view::not_yours(c)))?;
    if h.plan != "business" && !h.plan.is_empty() {
        let named = h.named()?;
        if named.iter().any(|n| n.name == c) {
            return Err(fail("cluster_frozen", view::frozen(c, &h.ws_name, &h.plan)));
        }
        return Err(fail(
            "named_clusters_need_business",
            view::NAMED_ON_BUSINESS,
        ));
    }
    let named = h.named()?;
    let found = named
        .iter()
        .find(|n| n.name == c)
        .filter(|_| h.people().is_some_and(|p| p.in_cluster(&h.me(), c)));
    match found {
        None => Err(fail("not_a_cluster_you_are_in", view::not_yours(c))),
        Some(n) if n.frozen => Err(fail("cluster_frozen", view::frozen(c, &h.ws_name, &h.plan))),
        Some(_) => Ok(()),
    }
}

fn registry(ctx: &Ctx) -> Result<Registry, Error> {
    Ok(Registry::resolve(
        &super::prompt::load_instances()?,
        ctx.io.env,
    ))
}

fn load(home: &Path) -> Result<Sharing, Error> {
    Sharing::load(home).map_err(|e| fail("sharing_unreadable", e))
}

fn save(home: &Path, s: &Sharing) -> Result<(), Error> {
    s.save(home).map_err(|e| fail("sharing_unwritable", e))
}

/// An instance by name, held to `sharing::shareable`.
fn shareable<'r>(registry: &'r Registry, name: &str) -> Result<&'r Resolved, Error> {
    let inst = registry
        .get(name)
        .map_err(|e| fail("no_such_instance", e))?;
    sharing::shareable(inst).map_err(|e| fail("never_shared", e))?;
    Ok(inst)
}

/// What an instance offered to teammates is, in a person's words.
fn what(inst: &Resolved) -> String {
    let gateway = matches!(inst.kind, "openai-compatible" | "openrouter-api")
        || (inst.backend.is_some() && inst.api_key_env.is_empty());
    if gateway {
        "gateway".into()
    } else {
        "API key".into()
    }
}

/// The accounts teammates' tasks use: those named with `--account`, else
/// those already marked, else, at a terminal, the one shareable account or
/// the one the person picks.
fn accounts(
    ctx: &mut Ctx,
    registry: &Registry,
    sharing: &Sharing,
    machine: &str,
) -> Result<BTreeSet<String>, Error> {
    if !ctx.f.accounts.is_empty() {
        return ctx
            .f
            .accounts
            .iter()
            .map(|n| shareable(registry, n.trim()).map(|i| i.name.clone()))
            .collect();
    }
    let marked: BTreeSet<String> = sharing
        .shareable
        .iter()
        .filter(|n| registry.get(n).is_ok_and(|i| sharing::shareable(i).is_ok()))
        .cloned()
        .collect();
    if !marked.is_empty() {
        return Ok(marked);
    }
    let candidates: Vec<&Resolved> = registry
        .instances
        .values()
        .filter(|i| sharing::shareable(i).is_ok())
        .collect();
    match candidates.as_slice() {
        [] => Err(fail(
            "no_shareable_account",
            format!(
                "{machine} has only a subscription login, which is never shared. Add an API key with gruntas connect"
            ),
        )),
        // With --yes, or nobody at the terminal, nothing follows to confirm
        // the account: it is named, even when it is the only one.
        _ if !super::chain::attended(ctx) || ctx.f.yes => Err(fail(
            "missing_argument",
            "name the account teammates' tasks use: --account <name>, an API-key or gateway account (repeatable)",
        )),
        [one] => Ok(BTreeSet::from([one.name.clone()])),
        many => {
            let choices: Vec<String> = many
                .iter()
                .map(|inst| format!("{}  {}", inst.name, what(inst)))
                .collect();
            let q = crate::output::problem::Question::select(
                "account",
                "Which account do teammates' tasks use?",
                choices,
            )
            .flag("--account");
            let i = super::input::select(ctx, &q, None)?;
            Ok(BTreeSet::from([many[i].name.clone()]))
        }
    }
}

/// Writes this machine's next record for `c`, after `held`; on a conflict
/// (another of the owner's devices wrote one meanwhile) once more after
/// the registry's. The revision written.
fn put(
    h: &Here,
    sharing: &Sharing,
    c: &str,
    joined: bool,
    slots: u32,
    instances: &BTreeSet<String>,
) -> Result<u64, Error> {
    let key = h.k.signing()?;
    let write = |after: u64| -> Result<u64, Error> {
        let rec = sharing::record(
            after,
            &h.ws,
            c,
            joined,
            slots,
            instances,
            &h.k.chain,
            h.k.device,
            h.k.device,
            &key,
            super::chain::now(),
        )
        .map_err(|e| fail("record_refused", e))?;
        h.api.put_cluster_record(&h.ws, &rec.bytes, &rec.signature)
    };
    let held = sharing.membership(&h.ws, c).map_or(0, |m| m.revision);
    match write(held) {
        Err(e) if e.code() == "record_conflict" => {
            // The registry's revision is the one a write chains onto,
            // behind this machine's or ahead of it.
            let stored = h
                .records()?
                .into_iter()
                .filter(|r| r.machine == h.k.device && r.cluster == c)
                .map(|r| r.revision)
                .max()
                .unwrap_or(0);
            write(stored)
        }
        other => other,
    }
}

/// `gruntas cluster join <c>`.
pub(super) fn join(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let c = one(args, "cluster join")?;
    // A subscription named with --account is refused before anything else.
    let registry = registry(ctx)?;
    for n in &ctx.f.accounts {
        shareable(&registry, n.trim())?;
    }
    let h = here(ctx, "gruntas cluster join")?;
    joinable(&h, &c)?;
    let mut sharing = load(&h.home)?;
    let machine = h.this_machine();
    let instances = accounts(ctx, &registry, &sharing, &machine)?;
    let agent_slots = u32::try_from(registry.subagents.max_host()).unwrap_or(u32::MAX);
    let given_slots = ctx.f.given.contains("slots");
    let slots = match ctx.f.slots {
        _ if !given_slots => sharing.cap(agent_slots),
        n if n >= 1 && n <= i64::from(agent_slots) => n as u32,
        n => {
            return Err(fail(
                "bad_flag",
                format!("--slots takes 1 to {agent_slots}, the agent slots {machine} has, not {n}"),
            ));
        }
    };
    let label = h.label(&c);
    if super::chain::attended(ctx) && !ctx.f.yes {
        let offered: Vec<view::Account> = instances
            .iter()
            .filter_map(|n| registry.instances.get(n))
            .map(|i| view::Account {
                name: i.name.clone(),
                what: what(i),
            })
            .collect();
        let never: Vec<view::Account> = registry
            .instances
            .values()
            .filter(|i| sharing::shareable(i).is_err())
            .map(|i| view::Account {
                name: i.name.clone(),
                what: sharing::login_word(i.kind).into(),
            })
            .collect();
        let question = format!(
            "{}Share it?",
            view::join_prompt(&machine, &label, &offered, &never, slots, agent_slots)
        );
        if !super::input::person_yes(ctx, "share", &question)? {
            return Err(crate::output::errors::cancelled());
        }
    }
    for n in &instances {
        sharing
            .mark(
                registry.get(n).map_err(|e| fail("no_such_instance", e))?,
                true,
            )
            .map_err(|e| fail("never_shared", e))?;
    }
    let revision = put(&h, &sharing, &c, true, slots, &instances)?;
    if given_slots {
        sharing.teammate_slots = Some(slots);
    }
    sharing.set(&h.ws, &c, revision, true);
    save(&h.home, &sharing)?;
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{}", view::joined(&machine, &c));
        return Ok(());
    }
    ctx.emit(&json!({"machine": machine, "workspace": h.ws, "cluster": c, "revision": revision, "accounts": instances, "teammateSlots": slots}).to_string())
}

/// `gruntas cluster leave <c>`: at once.
pub(super) fn leave(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let c = one(args, "cluster leave")?;
    let h = here(ctx, "gruntas cluster leave")?;
    let mut sharing = load(&h.home)?;
    let machine = h.this_machine();
    let label = h.label(&c);
    // Out here already, but the registry still holds this machine in (a
    // leave whose write failed): the record is written again.
    let listed = || {
        h.records().map(|rs| {
            rs.iter()
                .filter(|r| r.machine == h.k.device && r.cluster == c)
                .max_by_key(|r| r.revision)
                .is_some_and(|r| r.state == RecordState::In)
        })
    };
    if !sharing.membership(&h.ws, &c).is_some_and(|m| m.joined) && !listed()? {
        return Err(fail(
            "not_in_cluster",
            format!("{machine} isn't in {label}, so there is nothing to leave"),
        ));
    }
    // Here first: the machine stops offering itself whether or not the
    // registry takes the record.
    let held = sharing.membership(&h.ws, &c).map_or(0, |m| m.revision);
    sharing.set(&h.ws, &c, held, false);
    save(&h.home, &sharing)?;
    let revision = put(&h, &sharing, &c, false, 0, &BTreeSet::new())?;
    sharing.set(&h.ws, &c, revision, false);
    save(&h.home, &sharing)?;
    if ctx.format == Format::Human {
        let _ = writeln!(
            ctx.io.stdout,
            "{}",
            view::left(&machine, &label, sharing.private())
        );
        return Ok(());
    }
    ctx.emit(&json!({"machine": machine, "workspace": h.ws, "cluster": c, "revision": revision, "private": sharing.private()}).to_string())
}

/// What a named-cluster command changes.
pub(super) enum Named {
    Create,
    AddPerson,
    RemovePerson,
}

/// `gruntas cluster create | add-person | remove-person`, on Business, by
/// an admin's device: a signed people-list entry.
pub(super) fn named(ctx: &mut Ctx, args: &[String], what: Named) -> Result<(), Error> {
    let verb = match what {
        Named::Create => "cluster create",
        Named::AddPerson => "cluster add-person",
        Named::RemovePerson => "cluster remove-person",
    };
    let (c, person) = match (&what, args) {
        (Named::Create, [c]) => (c.trim().to_string(), None),
        (Named::AddPerson | Named::RemovePerson, [c, p]) => {
            (c.trim().to_string(), Some(p.trim().to_string()))
        }
        (Named::Create, _) => {
            return Err(Problem::new("missing_argument", "Name the cluster")
                .fix("Like this", "gruntas cluster create <name>")
                .into());
        }
        _ => {
            return Err(
                Problem::new("missing_argument", "Name the cluster and the person")
                    .fix("Like this", format!("gruntas {verb} <cluster> <person>"))
                    .into(),
            );
        }
    };
    // The plan is the key's: refused on Free and Pro before this machine's
    // keys are read.
    let plan = super::sync::keyed_client(ctx, &format!("gruntas {verb}"))?
        .verify_key()?
        .plan;
    if plan != "business" {
        return Err(fail(
            "named_clusters_need_business",
            view::NAMED_ON_BUSINESS,
        ));
    }
    let h = here(ctx, &format!("gruntas {verb}"))?;
    check_cluster(&c).map_err(|why| fail("bad_argument", format!("{c:?} {why}")))?;
    let list = h.people().ok_or_else(|| {
        Error::from(
            Problem::new(
                "people_list_unverified",
                format!("This machine can't verify {}'s people list yet", h.ws_name),
            )
            .why("An admin's machine starts it, and a code from an admin pins it here")
            .fix("Join with an admin's code", "gruntas workspace join"),
        )
    })?;
    let me = h.me();
    if !list.is_admin(&me) {
        return Err(Problem::new(
            "not_admin",
            format!("Only an admin of {} changes its clusters", h.ws_name),
        )
        .fix_elsewhere("Ask one to run", format!("gruntas {verb}"))
        .into());
    }
    let root_of = |p: &str| {
        list.people()
            .iter()
            .find(|x| x.name.eq_ignore_ascii_case(p) || x.user == p)
            .map(|x| (x.root, super::sync::printable(&x.name)))
            .ok_or_else(|| {
                Error::from(
                    Problem::new(
                        "no_such_person",
                        format!("{p} isn't on {}'s people list", h.ws_name),
                    )
                    .fix("See who is", "gruntas workspace people"),
                )
            })
    };
    let (change, done) = match (&what, person) {
        (Named::Create, _) => (
            Change::CreateCluster(c.clone()),
            format!("Created {c}. Add people: gruntas cluster add-person {c} <person>"),
        ),
        (Named::AddPerson, Some(p)) => {
            let (root, name) = root_of(&p)?;
            (
                Change::ClusterAdd(c.clone(), root),
                format!("Added {name} to {c}."),
            )
        }
        (Named::RemovePerson, Some(p)) => {
            let (root, name) = root_of(&p)?;
            (
                Change::ClusterRemove(c.clone(), root),
                format!("Removed {name} from {c}. Their sessions there start no new turn."),
            )
        }
        _ => unreachable!("matched above"),
    };
    let signer = Signer {
        root: me,
        device_seq: h.k.chain.head().seq,
        device: h.k.device,
    };
    let entry = list
        .next_entry(change, signer, super::chain::now())
        .sign(&h.k.signing()?)
        .map_err(|e| fail("entry_refused", e.message))?;
    list.extend(&entry, std::slice::from_ref(&h.k.chain))
        .map_err(|e| fail("entry_refused", e.message))?;
    match h
        .api
        .append_people(&h.ws, &[(&entry.bytes[..], &entry.signature[..])])
    {
        Err(e) if e.code() == "named_clusters_need_business" => {
            return Err(fail(
                "named_clusters_need_business",
                view::NAMED_ON_BUSINESS,
            ));
        }
        other => other?,
    };
    // A project restricted to the cluster: its key made again for the
    // people left, or wrapped to the one added, now (projects R-PRJ-25).
    if !matches!(what, Named::Create)
        && let Ok(held) = super::people::held(ctx, &format!("gruntas {verb}"))
        && let Ok((_, _, name)) = held.open()
    {
        super::project_share::after_cluster_change(ctx, &held.me(&name), &held.workspace);
    }
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{done}");
        return Ok(());
    }
    ctx.emit(&json!({"workspace": h.ws, "cluster": c, "said": done}).to_string())
}

/// `gruntas instance share <name> on|off` (R-CLU-9): unmarking takes
/// effect for the next task.
pub(super) fn instance_share(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (name, on) = match args {
        [n, s] if s == "on" => (n.trim(), true),
        [n, s] if s == "off" => (n.trim(), false),
        _ => {
            return Err(
                Problem::new("missing_argument", "Name the account and say on or off")
                    .fix("Like this", "gruntas instance share work-api on")
                    .into(),
            );
        }
    };
    let registry = registry(ctx)?;
    let home = super::chain::home(ctx)?;
    let mut sharing = load(&home)?;
    if on {
        let inst = registry
            .get(name)
            .map_err(|e| fail("no_such_instance", e))?;
        sharing
            .mark(inst, true)
            .map_err(|e| fail("never_shared", e))?;
    } else if !sharing.shareable.remove(name) {
        registry
            .get(name)
            .map_err(|e| fail("no_such_instance", e))?;
    }
    save(&home, &sharing)?;
    let said = match (on, sharing.private()) {
        (true, true) => format!(
            "{name} is shareable. This machine is private. Share it with gruntas cluster join default"
        ),
        (true, false) => {
            format!("{name} is shareable: teammates' tasks on this machine may use it")
        }
        (false, _) => format!("{name} is no longer shareable, from the next task"),
    };
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{said}");
        return Ok(());
    }
    ctx.emit(&json!({"instance": name, "shareable": on}).to_string())
}

/// `gruntas connect … --shareable`: the instance just connected, marked.
pub(super) fn mark_connected(inst: &Resolved, home: &Path) -> Result<(), Error> {
    let mut sharing = load(home)?;
    sharing
        .mark(inst, true)
        .map_err(|e| fail("never_shared", e))?;
    save(home, &sharing)
}

/// `gruntas server teammates [N|default]` (R-CLU-9): the one cap,
/// across every cluster and workspace, out of the agent slots.
pub(super) fn teammate_slots(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let registry = registry(ctx)?;
    let agent_slots = u32::try_from(registry.subagents.max_host()).unwrap_or(u32::MAX);
    let home = super::chain::home(ctx)?;
    let mut sharing = load(&home)?;
    match args {
        [] => {}
        [d] if d == "default" => sharing.teammate_slots = None,
        [n] => {
            let n: u32 = n.parse().ok().filter(|n| (1..=agent_slots).contains(n)).ok_or_else(|| fail("bad_argument", format!("teammate slots take 1 to {agent_slots}, the agent slots this machine has, or default, not {n:?}")))?;
            sharing.teammate_slots = Some(n);
        }
        _ => {
            return Err(fail(
                "unexpected_argument",
                "gruntas server teammates takes one number, or default",
            ));
        }
    }
    if !args.is_empty() {
        save(&home, &sharing)?;
    }
    let cap = sharing.cap(agent_slots);
    if ctx.format == Format::Human {
        let why = if sharing.teammate_slots.is_none() {
            " (the default: half, rounded up)"
        } else {
            ""
        };
        let _ = writeln!(ctx.io.stdout, "Teammate slots: {cap} of {agent_slots}{why}");
        return Ok(());
    }
    ctx.emit(&json!({"teammateSlots": cap, "agentSlots": agent_slots, "default": sharing.teammate_slots.is_none()}).to_string())
}

/// After `gruntas server install`: whether this machine's workspace has more
/// than one member, kept for `nudge`. Nothing is asked (the onboarding
/// spec, R-ONB-33, D18): the machine stays private until `gruntas cluster
/// join`.
pub(super) fn note_workspace(ctx: &Ctx) {
    note(ctx, None);
}

/// `note_workspace`, or with `within`, once only and quickly: the end
/// screen's.
fn note(ctx: &Ctx, within: Option<std::time::Duration>) {
    let Ok(home) = super::chain::home(ctx) else {
        return;
    };
    let Ok(mut sharing) = Sharing::load(&home) else {
        return;
    };
    let noted = if within.is_some() {
        sharing.workspace.is_some() || sharing.nudged
    } else {
        sharing.workspace.as_ref().is_some_and(|w| w.shared)
    };
    if noted || !sharing.private() {
        return;
    }
    let Ok(h) = here_within(ctx, "gruntas server install", within) else {
        return;
    };
    // A list that could not be read says nothing: it is asked again later.
    let Ok(list) = h.api.people_list(&h.ws) else {
        return;
    };
    let members = members(&list.entries);
    sharing.workspace = Some(sharing::Workspace {
        id: h.ws.clone(),
        name: h.ws_name.clone(),
        shared: members > 1,
    });
    let _ = save(&home, &sharing);
}

/// The end screen's `nudge`, the workspace noted first: once, and given up
/// after two seconds, so the screen is not held up by the registry.
pub(super) fn nudge_after_setup(ctx: &Ctx) -> Option<String> {
    note(ctx, Some(std::time::Duration::from_secs(2)));
    nudge(ctx)
}

/// How many people a served list names, read without verifying: only to
/// decide whether a question is worth asking.
fn members(entries: &[gruntas_api::clusters::Signed]) -> usize {
    let mut people = BTreeSet::new();
    for e in entries {
        match gruntas_client::people_list::Entry::decode(&e.bytes).map(|e| e.change) {
            Ok(Change::Start(p) | Change::Add(p)) => {
                people.insert(p.root);
            }
            Ok(Change::Remove(root)) => {
                people.remove(&root);
            }
            _ => {}
        }
    }
    people.len()
}

/// `gruntas status`'s nudge, once, on a private machine of a workspace
/// with more than one member (R-CLU-11). Read from this machine's own
/// file: no registry call.
pub(super) fn nudge(ctx: &Ctx) -> Option<String> {
    let home = super::chain::home(ctx).ok()?;
    let mut sharing = Sharing::load(&home).ok()?;
    let ws = sharing.workspace.clone().filter(|w| w.shared)?;
    if sharing.nudged || !sharing.private() {
        return None;
    }
    let machine = gruntas_client::keystore::Keystore::new(&home)
        .device_list()
        .ok()
        .flatten()
        .and_then(|chain| {
            let me = gruntas_client::keystore::Keystore::new(&home)
                .device()
                .ok()
                .flatten()?
                .id();
            chain
                .devices()
                .iter()
                .find(|d| d.id() == me)
                .map(|d| super::sync::printable(&d.name))
        })?;
    sharing.nudged = true;
    sharing.save(&home).ok()?;
    Some(view::nudge(&machine, &ws.name))
}
