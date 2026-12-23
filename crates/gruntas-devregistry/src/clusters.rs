//! A workspace's people list and its machines' cluster records (the
//! clusters spec, R-CLU-26), standing in for the registry's: both kept as
//! opaque signed bytes and served in order, the people list with its head.
//! The stand-in reads only what chaining needs — an entry's seq and prev
//! (`people_list::link`), a record's workspace, cluster, machine and
//! revision — and refuses a write that does not chain: `409
//! people_list_conflict` with the head it holds, `409 record_conflict` with
//! the revision it holds. A people-list write must also pass the clients'
//! verifier (`people_list::PeopleList::verify`) against the device lists it
//! holds, or it is `422 people_list_refused` with the verifier's code in
//! `details.code`: an entry every reader refuses would freeze the list.
//! Cluster records are read by the machine they name, so it only chains
//! them. Every call is signed by a device (`sync::signed`); who is a
//! member is the registry's policy and not modelled here.
//!
//! - `GET  /v1/workspaces/:ws/people` → `{entries: [{bytes, signature}],
//!   head: {seq, hash} | null}`
//! - `POST /v1/workspaces/:ws/people` `{entries: [{bytes, signature}]}`,
//!   the first chaining onto the head (seq 0 with zero prev on an empty
//!   list), each next onto the one before → `{head}`
//! - `GET  /v1/workspaces/:ws/cluster_records` → `{records: [{bytes,
//!   signature}]}`, the newest of each cluster and machine, in the order
//!   they were written
//! - `PUT  /v1/workspaces/:ws/cluster_records` `{record: {bytes,
//!   signature}}`, revision one past the stored one (1 for the first)
//! - `GET  /v1/workspaces/:ws/clusters` → `{clusters: [{name, frozen}]}`,
//!   the named clusters the list's create entries made, frozen while the
//!   key's plan is not Business (D14, R-CLU-5a). A create entry posted on
//!   such a plan is `402 named_clusters_need_business`.
//! - `PUT  /v1/workspaces/:ws/teammate_presence` `{presence: {sealed,
//!   ttl}}`: a shared machine's announcement to its teammates (CL05),
//!   sealed to their devices, for `ttl` seconds (10–120) → `{presence:
//!   {device, expires_at}}`. By a member's device; opaque here.
//! - `GET  /v1/workspaces/:ws/teammate_presences` → `{presences: [{device,
//!   user, sealed, updated_at, expires_at, online}]}`: every member's
//!   machine's, expired ones included, `online` by this clock. Members
//!   only; `user` is the machine's owner, whose device list says whether
//!   the device is theirs.

use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, hex};
use crate::sync::blob;
use gruntas_client::cluster::Record;
use gruntas_client::people_list;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// The most entries one post takes.
const MOST_ENTRIES: usize = 64;
/// The most bytes one entry or record takes.
const MOST_BYTES: usize = 4096;

/// One workspace's: its people list's entries, and its cluster records.
#[derive(Clone, Debug, Default)]
pub struct Workspace {
    pub people: Vec<Signed>,
    pub records: Vec<Signed>,
    /// Its members and their roles (`invites.rs`).
    pub members: Vec<crate::invites::Member>,
    /// Shared machines' announcements to their teammates, by device: the
    /// owner's person and the presence.
    pub teammate_presences: HashMap<String, (String, crate::sync::Presence)>,
    /// The workspace key's generations wrapped to each person, by
    /// (generation, person) (`projects.rs`).
    pub workspace_keys: HashMap<(u32, String, String), crate::projects::Wrap>,
    /// Shared projects' rotated keys wrapped to each person, by (project,
    /// generation, person, sender) (`projects.rs`).
    pub project_keys: HashMap<(String, u32, String, String), crate::projects::Wrap>,
    /// Members' share requests, oldest first (`projects.rs`).
    pub share_requests: Vec<crate::projects::Request>,
}

/// The most bytes a teammates' announcement takes: the record and up to
/// 256 recipients.
const TEAMMATE_SEALED_BYTES: usize = 48 * 1024;

/// Bytes and the signature beside them, as stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Signed {
    pub bytes: Vec<u8>,
    pub signature: Vec<u8>,
}

impl Signed {
    fn json(&self) -> Json {
        Json::map([
            ("bytes", Json::str(hex(&self.bytes))),
            ("signature", Json::str(hex(&self.signature))),
        ])
    }

    fn of(v: &Value) -> Result<Signed, Resp> {
        let field = |k: &str, bytes: Option<usize>| match v.get(k).map(|m| &m.value) {
            Some(Value::Str(s)) => blob(k, s, bytes, Some(MOST_BYTES)),
            _ => Err(invalid(k, "must be hex")),
        };
        Ok(Signed {
            bytes: field("bytes", None)?,
            signature: field("signature", Some(64))?,
        })
    }
}

fn head_of(people: &[Signed]) -> Json {
    match people.last() {
        None => Json::Null,
        Some(e) => {
            let hash = sha(&e.bytes);
            Json::map([
                ("seq", Json::Int(people.len() as i64 - 1)),
                ("hash", Json::str(hex(&hash))),
            ])
        }
    }
}

fn sha(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn body(req: &mut Req) -> Result<Value, Resp> {
    let raw = req
        .read_body(1 << 20)
        .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
    crate::json::parse(&raw).ok_or_else(crate::errors::bad_request)
}

/// `/v1/workspaces/:ws/…`, each call signed by a device.
pub fn route(a: &App, req: &mut Req, m: &str, ws: &str, rest: &[&str]) -> Resp {
    let get = m == "GET" || m == "HEAD";
    match (m, rest) {
        (_, ["people"]) if get => crate::sync::signed(a, req, |a, _, _| people(a, ws)),
        ("POST", ["people"]) => crate::sync::signed(a, req, |a, req, _| append_people(a, req, ws)),
        (_, ["cluster_records"]) if get => crate::sync::signed(a, req, |a, _, _| records(a, ws)),
        (_, ["clusters"]) if get => crate::sync::signed(a, req, |a, req, _| named(a, req, ws)),
        ("PUT", ["cluster_records"]) => {
            crate::sync::signed(a, req, |a, req, _| put_record(a, req, ws))
        }
        // Who is a member, an invitation, a co-member's device list and
        // the invite pairing (`invites.rs`, R-CLU-2).
        (_, ["members"]) if get => {
            crate::sync::signed(a, req, |a, req, _| crate::invites::members(a, req, ws))
        }
        // A teammate's session, written by the shared machine hosting it
        // (R-CLU-14): the person's own session calls, as the teammate's.
        (_, ["members", user, rest @ ..]) if !rest.is_empty() => {
            crate::holder_route(a, req, m, ws, user, rest)
        }
        ("POST", ["invitations"]) => {
            crate::sync::signed(a, req, |a, req, _| crate::invites::invite(a, req, ws))
        }
        (_, ["device_lists", user]) if get => crate::sync::signed(a, req, |a, req, _| {
            crate::invites::device_list(a, req, ws, user)
        }),
        ("POST", ["invite_pairing"]) => {
            crate::sync::signed(a, req, |a, req, by| crate::invites::open(a, req, ws, by))
        }
        ("POST", ["join_requests"]) => {
            crate::sync::signed(a, req, |a, req, _| crate::invites::request_join(a, req, ws))
        }
        // A teammate's command to another member's machine (R-CLU-13,
        // `commands.rs`).
        ("POST", ["devices", target, "commands"]) => crate::sync::signed(a, req, |a, req, by| {
            crate::commands::send_teammate(a, req, ws, target, by)
        }),
        // A shared machine's announcement to its teammates (CL05).
        ("PUT", ["teammate_presence"]) => {
            crate::sync::signed(a, req, |a, req, by| put_teammate_presence(a, req, ws, by))
        }
        (_, ["teammate_presences"]) if get => {
            crate::sync::signed(a, req, |a, req, _| teammate_presences(a, req, ws))
        }
        _ => crate::errors::error(
            404,
            "no_such_endpoint",
            "No such endpoint. Check the path and the method — GET / lists the versions this API serves.",
            None,
        ),
    }
}

/// GET /v1/workspaces/:ws/people.
pub fn people(app: &App, ws: &str) -> Resp {
    let s = app.lock();
    let people = s.sync.workspaces.get(ws).map_or(&[][..], |w| &w.people[..]);
    Resp::json(
        200,
        &Json::map([
            (
                "entries",
                Json::Arr(people.iter().map(Signed::json).collect()),
            ),
            ("head", head_of(people)),
        ]),
    )
}

/// POST /v1/workspaces/:ws/people.
pub fn append_people(app: &App, req: &mut Req, ws: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let v = body(req)?;
        let given = match v.get("entries").map(|m| &m.value) {
            Some(Value::Arr(a)) if !a.is_empty() && a.len() <= MOST_ENTRIES => {
                a.iter().map(Signed::of).collect::<Result<Vec<_>, _>>()?
            }
            _ => {
                return Err(invalid(
                    "entries",
                    &format!("must be 1 to {MOST_ENTRIES} entries"),
                ));
            }
        };
        let mut s = app.lock();
        let held = s
            .sync
            .workspaces
            .get(ws)
            .map(|w| w.people.clone())
            .unwrap_or_default();
        let mut chain = held.clone();
        let business = crate::auth::machine_limit(req).is_none();
        if !business
            && given.iter().any(|e| {
                people_list::Entry::decode(&e.bytes)
                    .is_ok_and(|e| matches!(e.change, people_list::Change::CreateCluster(_)))
            })
        {
            return Err(error(
                402,
                "named_clusters_need_business",
                "Named clusters are on Business — default works now: --on cluster:default",
                None,
            ));
        }
        crate::projects::gate(req, &held, &given)?;
        for e in given {
            let (seq, prev) =
                people_list::link(&e.bytes).map_err(|x| invalid("entries", &x.message))?;
            if seq != chain.len() as u64 || prev != chain.last().map_or([0; 32], |l| sha(&l.bytes))
            {
                let details = Json::map([("head", head_of(&held))]);
                return Err(error(
                    409,
                    "people_list_conflict",
                    "the entry does not chain onto the people list's head",
                    Some(details),
                ));
            }
            chain.push(e);
        }
        // The clients' own rules, run before the bytes are kept: one entry
        // every reader refuses would freeze the list for good, and with it
        // every removal after it (as for the device list, crypto.md).
        let chains: Vec<_> = s
            .sync
            .people
            .values()
            .filter_map(|p| p.verified().ok().flatten())
            .collect();
        let entries = chain
            .iter()
            .map(|e| people_list::SignedEntry::from_parts(e.bytes.clone(), &e.signature))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|x| invalid("entries", &x.message))?;
        // A list that no longer verifies against the device lists held now
        // (an admin started their device list over, and the old one is
        // gone) is only chained, so it is never frozen by it.
        let held_verifies = held.is_empty()
            || people_list::PeopleList::verify(&entries[..held.len()], None, &chains, ws).is_ok();
        if let Err(x) = people_list::PeopleList::verify(&entries, None, &chains, ws)
            && held_verifies
        {
            let details = Json::map([("code", Json::str(x.code()))]);
            return Err(error(422, "people_list_refused", &x.message, Some(details)));
        }
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        w.people = chain;
        Ok(Resp::json(200, &Json::map([("head", head_of(&w.people))])))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/clusters: the named clusters the people list's
/// create entries made, in order, each frozen unless the key's plan is
/// Business.
pub fn named(app: &App, req: &Req, ws: &str) -> Resp {
    let frozen = crate::auth::machine_limit(req).is_some();
    let s = app.lock();
    let people = s.sync.workspaces.get(ws).map_or(&[][..], |w| &w.people[..]);
    let clusters = people
        .iter()
        .filter_map(
            |e| match people_list::Entry::decode(&e.bytes).ok()?.change {
                people_list::Change::CreateCluster(name) => Some(Json::map([
                    ("name", Json::str(name)),
                    ("frozen", Json::Raw(frozen.to_string())),
                ])),
                _ => None,
            },
        )
        .collect();
    Resp::json(200, &Json::map([("clusters", Json::Arr(clusters))]))
}

fn not_a_member() -> Resp {
    error(
        403,
        "not_a_member",
        "this person is not a member of the workspace",
        None,
    )
}

/// PUT /v1/workspaces/:ws/teammate_presence, by `device`.
pub fn put_teammate_presence(app: &App, req: &mut Req, ws: &str, device: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let v = body(req)?;
        let given = v
            .get("presence")
            .map(|m| m.value.clone())
            .filter(|v| matches!(v, Value::Obj(_)))
            .unwrap_or(Value::Null);
        let f = given.fields();
        let sealed = match f.get_value("sealed") {
            Some(Value::Str(h)) => blob("sealed", h, None, Some(TEAMMATE_SEALED_BYTES))?,
            _ => return Err(invalid("sealed", "must be hex")),
        };
        let mut s = app.lock();
        let now = s.now();
        crate::invites::role(&mut s.sync, req, ws).ok_or_else(not_a_member)?;
        let expires_at = now + crate::sync::ttl_within(&f, 30, 10..=120)?;
        let person = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        let created_at = w
            .teammate_presences
            .get(device)
            .map_or(now, |(_, p)| p.created_at);
        w.teammate_presences.insert(
            device.to_owned(),
            (
                person,
                crate::sync::Presence {
                    sealed,
                    created_at,
                    updated_at: now,
                    expires_at,
                },
            ),
        );
        let answer = Json::map([
            ("device", Json::str(device)),
            (
                "expires_at",
                Json::str(crate::store::rfc3339_nano(expires_at)),
            ),
        ]);
        Ok(Resp::json(200, &Json::map([("presence", answer)])))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/teammate_presences.
pub fn teammate_presences(app: &App, req: &Req, ws: &str) -> Resp {
    let mut s = app.lock();
    let now = s.now();
    if crate::invites::role(&mut s.sync, req, ws).is_none() {
        return not_a_member();
    }
    let w = s.sync.workspaces.get(ws);
    let mut held: Vec<(&String, &(String, crate::sync::Presence))> =
        w.map_or_else(Vec::new, |w| w.teammate_presences.iter().collect());
    held.sort_by_key(|(d, (_, p))| (p.created_at, (*d).clone()));
    let listed = held
        .into_iter()
        .map(|(d, (user, p))| {
            Json::map([
                ("device", Json::str(d)),
                ("user", Json::str(user)),
                ("sealed", Json::str(hex(&p.sealed))),
                (
                    "updated_at",
                    Json::str(crate::store::rfc3339_nano(p.updated_at)),
                ),
                (
                    "expires_at",
                    Json::str(crate::store::rfc3339_nano(p.expires_at)),
                ),
                ("online", Json::Raw((p.expires_at > now).to_string())),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("presences", Json::Arr(listed))]))
}

/// GET /v1/workspaces/:ws/cluster_records.
pub fn records(app: &App, ws: &str) -> Resp {
    let s = app.lock();
    let records = s
        .sync
        .workspaces
        .get(ws)
        .map_or(&[][..], |w| &w.records[..]);
    Resp::json(
        200,
        &Json::map([(
            "records",
            Json::Arr(records.iter().map(Signed::json).collect()),
        )]),
    )
}

/// PUT /v1/workspaces/:ws/cluster_records.
pub fn put_record(app: &App, req: &mut Req, ws: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let v = body(req)?;
        let given = Signed::of(
            &v.get("record")
                .map(|m| m.value.clone())
                .unwrap_or(Value::Null),
        )?;
        let r = Record::decode(&given.bytes).map_err(|x| invalid("record", &x.message))?;
        if r.workspace != ws {
            return Err(invalid("record", "names another workspace"));
        }
        let mut s = app.lock();
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        let key = r.key();
        let at = w
            .records
            .iter()
            .position(|x| Record::decode(&x.bytes).is_ok_and(|x| x.key() == key));
        let stored = at.map_or(0, |i| {
            Record::decode(&w.records[i].bytes).map_or(0, |x| x.revision)
        });
        if r.revision != stored + 1 {
            let details = Json::map([("revision", Json::Int(stored as i64))]);
            return Err(error(
                409,
                "record_conflict",
                &format!("the record is at revision {stored}, and a write takes the next"),
                Some(details),
            ));
        }
        if let Some(i) = at {
            w.records.remove(i);
        }
        w.records.push(given);
        Ok(Resp::json(
            200,
            &Json::map([("revision", Json::Int(r.revision as i64))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// `POST /_people_list/inject?ws=W` `{bytes, signature}`: the stand-in
/// playing a hostile registry, for a test — the entry is put at the end of
/// `W`'s list as it came, verified by nothing, and served from then on.
/// With `&clear=1` and no body, `W`'s list is emptied instead. With
/// `&keep=N`, only its first `N` entries are kept first: served alone, an
/// older list (a rollback, a withheld entry); with a body after them, a
/// fork. Stand-in only.
pub fn inject(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let ws = req.query_get("ws");
        if req.query_get("clear") == "1" {
            let mut s = app.lock();
            s.sync.workspaces.entry(ws).or_default().people.clear();
            return Ok(Resp::json(200, &Json::map([("head", Json::Null)])));
        }
        let keep = match req.query_get("keep").as_str() {
            "" => None,
            n => Some(
                n.parse::<usize>()
                    .map_err(|_| invalid("keep", "must be a whole number"))?,
            ),
        };
        let raw = req
            .read_body(1 << 20)
            .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
        let given = if raw.is_empty() && keep.is_some() {
            None
        } else {
            let v = crate::json::parse(&raw).ok_or_else(crate::errors::bad_request)?;
            Some(Signed::of(&v)?)
        };
        let mut s = app.lock();
        let w = s.sync.workspaces.entry(ws).or_default();
        if let Some(n) = keep {
            w.people.truncate(n);
        }
        w.people.extend(given);
        Ok(Resp::json(200, &Json::map([("head", head_of(&w.people))])))
    };
    run().unwrap_or_else(|r| r)
}

/// `POST /_people_list/cut_device_list?user=U&keep=N`: the stand-in
/// playing a hostile registry, for a test — `U`'s device list is served to
/// co-members (`/v1/workspaces/:ws/device_lists/U`) cut to its first `N`
/// entries from then on; with no `keep`, whole again. Stand-in only.
pub fn cut_device_list(app: &App, req: &mut Req) -> Resp {
    let user = req.query_get("user");
    let keep = req.query_get("keep");
    let mut s = app.lock();
    if keep.is_empty() {
        s.sync.device_list_cuts.remove(&user);
    } else {
        let Ok(n) = keep.parse::<usize>() else {
            return invalid("keep", "must be a whole number");
        };
        s.sync.device_list_cuts.insert(user, n);
    }
    Resp::json(200, &Json::map([]))
}

/// Workspaces by id.
pub type Workspaces = HashMap<String, Workspace>;
