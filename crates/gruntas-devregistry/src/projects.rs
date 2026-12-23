//! Sharing a project with its workspace (the projects spec, R-PRJ-21,
//! R-PRJ-22, R-PRJ-28, D26), standing in for gruntas/cloud's (PC01): the
//! readable project record and the plan gates, the workspace key's wraps,
//! shared projects' rotated keys' wraps (PJ10),
//! members' share requests and each shared project's own central store.
//! The wire contract is `gruntas_api::projects`.
//!
//! The project entries are people-list entries, stored as opaque bytes
//! with the rest (`clusters.rs`). The stand-in reads only what its plan
//! gates need from them — a share's and a restriction's project id
//! (`people_list::Entry::decode`) — and refuses, before the clients' own
//! verifier runs: a share past Free's one shared project (`402
//! shared_projects_need_pro`), a restriction below Business (`402
//! restricted_projects_need_business`). The plan is the posting key's
//! (`auth::machine_limit`), as the stand-in's person belongs to one
//! workspace.
//!
//! Wraps and requests are opaque sealed bytes. A shared project's store
//! is the person's store (`state.rs`) kept under `project:<ws>:<id>`,
//! which any member's device reads and writes. Who is a member is the
//! registry's policy (`invites::role`); every call is signed by a device.

use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, hex};
use crate::sync::blob;
use gruntas_client::people_list::{Change, Entry};

/// The most bytes a wrap or a request takes sealed.
const SEALED_MOST: usize = 64 * 1024;
/// The most share requests a workspace holds open.
const MOST_REQUESTS: usize = 256;

/// A workspace key wrapped to one person.
#[derive(Clone, Debug)]
pub struct Wrap {
    pub from: String,
    pub sealed: Vec<u8>,
}

/// A member's share request.
#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub user: String,
    pub from: String,
    pub sealed: Vec<u8>,
}

/// The plan the posting key's person is on.
pub fn plan(req: &Req) -> &'static str {
    match crate::auth::machine_limit(req) {
        None => "business",
        Some((p, _)) => p,
    }
}

/// The plan gates on a people-list post (D26): with `held` the entries the
/// registry holds and `given` those posted, a refusal when the post shares
/// a second project on Free or restricts one below Business.
pub fn gate(
    req: &Req,
    held: &[crate::clusters::Signed],
    given: &[crate::clusters::Signed],
) -> Result<(), Resp> {
    let changes = |es: &[crate::clusters::Signed]| {
        es.iter()
            .filter_map(|e| Entry::decode(&e.bytes).ok().map(|e| e.change))
            .collect::<Vec<_>>()
    };
    let (held, given) = (changes(held), changes(given));
    let plan = plan(req);
    let shares = |c: &[Change]| c.iter().filter(|c| matches!(c, Change::Share(_))).count();
    if plan == "free" && shares(&given) > 0 && shares(&held) + shares(&given) > 1 {
        return Err(error(
            402,
            "shared_projects_need_pro",
            "Free shares one project with its workspace — share more on Pro: gruntas billing",
            None,
        ));
    }
    if plan != "business" && given.iter().any(|c| matches!(c, Change::Restrict(..))) {
        return Err(error(
            402,
            "restricted_projects_need_business",
            "Restricting a project to a cluster is on Business — open projects work now",
            None,
        ));
    }
    Ok(())
}

fn not_a_member() -> Resp {
    error(
        403,
        "not_a_member",
        "this person is not a member of the workspace",
        None,
    )
}

fn body(req: &mut Req, field: &str) -> Result<Vec<crate::json::Member>, Resp> {
    let raw = req
        .read_body(1 << 20)
        .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
    let v = crate::json::parse(&raw).ok_or_else(crate::errors::bad_request)?;
    match v.get(field).map(|m| m.value.clone()) {
        Some(Value::Obj(m)) => Ok(m),
        _ => Err(invalid(field, "must be an object")),
    }
}

fn text(m: &[crate::json::Member], field: &str) -> Result<String, Resp> {
    match m.iter().find(|x| x.key == field).map(|x| &x.value) {
        Some(Value::Str(s)) if !s.is_empty() && s.len() <= 128 => Ok(s.clone()),
        _ => Err(invalid(field, "must be a string")),
    }
}

/// A sealed blob, hex, of at most `SEALED_MOST` bytes.
fn sealed(m: &[crate::json::Member]) -> Result<Vec<u8>, Resp> {
    match m.iter().find(|x| x.key == "sealed").map(|x| &x.value) {
        Some(Value::Str(s)) => blob("sealed", s, None, Some(SEALED_MOST)),
        _ => Err(invalid("sealed", "must be hex")),
    }
}

/// `/v1/workspaces/:ws/{projects, workspace_keys, share_requests}…`, each
/// signed by a device; None for any other path.
pub fn route(a: &App, req: &mut Req, m: &str, ws: &str, rest: &[&str]) -> Option<Resp> {
    let get = m == "GET" || m == "HEAD";
    Some(match (m, rest) {
        (_, ["projects"]) if get => crate::sync::signed(a, req, |a, req, _| projects(a, req, ws)),
        ("PUT", ["workspace_keys", generation, user]) => {
            crate::sync::signed(a, req, |a, req, by| {
                put_wrap(a, req, ws, generation, user, by)
            })
        }
        (_, ["workspace_keys"]) if get => {
            crate::sync::signed(a, req, |a, req, _| wraps(a, req, ws))
        }
        ("PUT", ["projects", project, "keys", generation, user]) => {
            crate::sync::signed(a, req, |a, req, by| {
                put_project_key(a, req, ws, project, generation, user, by)
            })
        }
        (_, ["project_keys"]) if get => {
            crate::sync::signed(a, req, |a, req, _| project_keys(a, req, ws))
        }
        ("POST", ["share_requests"]) => {
            crate::sync::signed(a, req, |a, req, _| file_request(a, req, ws))
        }
        (_, ["share_requests"]) if get => {
            crate::sync::signed(a, req, |a, req, _| requests(a, req, ws))
        }
        ("DELETE", ["share_requests", id]) => {
            crate::sync::signed(a, req, |a, req, _| end_request(a, req, ws, id))
        }
        (_, ["projects", project, "state", "records", id]) if m == "PUT" => {
            let at = store_key(ws, project);
            crate::sync::signed(a, req, |a, req, by| {
                member(a, req, ws)
                    .unwrap_or_else(|| crate::state::put_in(a, req, id, by, Some(&at)))
            })
        }
        ("DELETE", ["projects", project, "state", "records", id]) => {
            let at = store_key(ws, project);
            crate::sync::signed(a, req, |a, req, by| {
                member(a, req, ws)
                    .unwrap_or_else(|| crate::state::remove_in(a, req, id, by, Some(&at)))
            })
        }
        (_, ["projects", project, "state", "feed"]) if get => {
            let at = store_key(ws, project);
            crate::sync::signed(a, req, |a, req, by| {
                member(a, req, ws).unwrap_or_else(|| crate::state::feed_in(a, req, by, Some(&at)))
            })
        }
        _ => return None,
    })
}

/// A shared project's store, among the people's.
fn store_key(ws: &str, project: &str) -> String {
    format!("project:{ws}:{}", project.to_ascii_lowercase())
}

/// The refusal when the caller is not a member of `ws`.
fn member(a: &App, req: &Req, ws: &str) -> Option<Resp> {
    let mut s = a.lock();
    crate::invites::role(&mut s.sync, req, ws)
        .is_none()
        .then(not_a_member)
}

/// GET /v1/workspaces/:ws/projects: the plan, and the shared projects the
/// list's entries leave, each restricted or not.
fn projects(a: &App, req: &Req, ws: &str) -> Resp {
    if let Some(r) = member(a, req, ws) {
        return r;
    }
    let s = a.lock();
    let people = s.sync.workspaces.get(ws).map_or(&[][..], |w| &w.people[..]);
    let mut listed: Vec<([u8; 32], bool)> = Vec::new();
    for e in people.iter().filter_map(|e| Entry::decode(&e.bytes).ok()) {
        match e.change {
            Change::Share(x) => listed.push((x.project, false)),
            Change::Restrict(p, _) => listed
                .iter_mut()
                .filter(|(id, _)| *id == p)
                .for_each(|x| x.1 = true),
            Change::Open(p) => listed
                .iter_mut()
                .filter(|(id, _)| *id == p)
                .for_each(|x| x.1 = false),
            _ => {}
        }
    }
    let projects = listed
        .into_iter()
        .map(|(id, r)| {
            Json::map([
                ("id", Json::str(hex(&id))),
                ("restricted", Json::Raw(r.to_string())),
            ])
        })
        .collect();
    Resp::json(
        200,
        &Json::map([
            ("plan", Json::str(plan(req))),
            ("projects", Json::Arr(projects)),
        ]),
    )
}

/// PUT /v1/workspaces/:ws/workspace_keys/:generation/:user.
fn put_wrap(a: &App, req: &mut Req, ws: &str, generation: &str, user: &str, by: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let generation: u32 = generation
            .parse()
            .ok()
            .filter(|g| *g >= 1)
            .ok_or_else(|| invalid("generation", "must be a whole number from 1"))?;
        let f = body(req, "wrap")?;
        let from = text(&f, "from")?;
        // A wrap is the signing device's own: no one puts one in another's
        // name.
        if from != by {
            return Err(invalid("from", "must be the signing device"));
        }
        let sealed = sealed(&f)?;
        let mut s = a.lock();
        crate::invites::role(&mut s.sync, req, ws).ok_or_else(not_a_member)?;
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        // One per sender: two admins' wraps of one generation (a race to
        // make it) both stay, and a reader takes the one the list names.
        w.workspace_keys.insert(
            (generation, user.to_owned(), from.clone()),
            Wrap { from, sealed },
        );
        Ok(Resp::json(200, &Json::map([])))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/workspace_keys: the caller's own wraps.
fn wraps(a: &App, req: &Req, ws: &str) -> Resp {
    if let Some(r) = member(a, req, ws) {
        return r;
    }
    let me = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
    let s = a.lock();
    let mut mine: Vec<(&(u32, String, String), &Wrap)> =
        s.sync.workspaces.get(ws).map_or_else(Vec::new, |w| {
            w.workspace_keys
                .iter()
                .filter(|((_, u, _), _)| *u == me)
                .collect()
        });
    mine.sort_by_key(|((g, _, f), _)| (*g, f.clone()));
    let listed = mine
        .into_iter()
        .map(|((g, _, _), w)| {
            Json::map([
                ("generation", Json::Int(i64::from(*g))),
                ("from", Json::str(&w.from)),
                ("sealed", Json::str(hex(&w.sealed))),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("wraps", Json::Arr(listed))]))
}

/// A project key's wrap, keyed by (project, generation, person, sender).
type ProjectKeyAt = (String, u32, String, String);

/// PUT /v1/workspaces/:ws/projects/:project/keys/:generation/:user.
fn put_project_key(
    a: &App,
    req: &mut Req,
    ws: &str,
    project: &str,
    generation: &str,
    user: &str,
    by: &str,
) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let generation: u32 = generation
            .parse()
            .ok()
            .filter(|g| *g >= 2)
            .ok_or_else(|| invalid("generation", "must be a whole number from 2"))?;
        if project.len() != 64 || !project.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid("project", "must be 64 hex digits"));
        }
        let f = body(req, "wrap")?;
        let from = text(&f, "from")?;
        if from != by {
            return Err(invalid("from", "must be the signing device"));
        }
        let sealed = sealed(&f)?;
        let mut s = a.lock();
        crate::invites::role(&mut s.sync, req, ws).ok_or_else(not_a_member)?;
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        w.project_keys.insert(
            (
                project.to_ascii_lowercase(),
                generation,
                user.to_owned(),
                from.clone(),
            ),
            Wrap { from, sealed },
        );
        Ok(Resp::json(200, &Json::map([])))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/project_keys: the caller's own wraps.
fn project_keys(a: &App, req: &Req, ws: &str) -> Resp {
    if let Some(r) = member(a, req, ws) {
        return r;
    }
    let me = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
    let s = a.lock();
    let mut mine: Vec<(&ProjectKeyAt, &Wrap)> =
        s.sync.workspaces.get(ws).map_or_else(Vec::new, |w| {
            w.project_keys
                .iter()
                .filter(|((_, _, u, _), _)| *u == me)
                .collect()
        });
    mine.sort_by_key(|((p, g, _, f), _)| (p.clone(), *g, f.clone()));
    let listed = mine
        .into_iter()
        .map(|((p, g, _, _), w)| {
            Json::map([
                ("project", Json::str(p)),
                ("generation", Json::Int(i64::from(*g))),
                ("from", Json::str(&w.from)),
                ("sealed", Json::str(hex(&w.sealed))),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("wraps", Json::Arr(listed))]))
}

/// POST /v1/workspaces/:ws/share_requests.
fn file_request(a: &App, req: &mut Req, ws: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let f = body(req, "request")?;
        let from = text(&f, "from")?;
        let sealed = sealed(&f)?;
        let user = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
        let mut s = a.lock();
        crate::invites::role(&mut s.sync, req, ws).ok_or_else(not_a_member)?;
        let id = format!("shr_{}", &crate::store::random_token()[..16]);
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        if w.share_requests.len() >= MOST_REQUESTS {
            return Err(error(
                429,
                "too_many_requests",
                "the workspace has too many share requests open",
                None,
            ));
        }
        w.share_requests.push(Request {
            id: id.clone(),
            user,
            from,
            sealed,
        });
        Ok(Resp::json(
            200,
            &Json::map([("request", Json::map([("id", Json::str(id))]))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/share_requests.
fn requests(a: &App, req: &Req, ws: &str) -> Resp {
    if let Some(r) = member(a, req, ws) {
        return r;
    }
    let s = a.lock();
    let listed = s.sync.workspaces.get(ws).map_or_else(Vec::new, |w| {
        w.share_requests
            .iter()
            .map(|r| {
                Json::map([
                    ("id", Json::str(&r.id)),
                    ("user", Json::str(&r.user)),
                    ("from", Json::str(&r.from)),
                    ("sealed", Json::str(hex(&r.sealed))),
                ])
            })
            .collect()
    });
    Resp::json(200, &Json::map([("requests", Json::Arr(listed))]))
}

/// DELETE /v1/workspaces/:ws/share_requests/:id.
fn end_request(a: &App, req: &Req, ws: &str, id: &str) -> Resp {
    if let Some(r) = member(a, req, ws) {
        return r;
    }
    let mut s = a.lock();
    let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
    let before = w.share_requests.len();
    w.share_requests.retain(|r| r.id != id);
    if w.share_requests.len() == before {
        return error(404, "no_request", "there is no such share request", None);
    }
    Resp::json(200, &Json::map([]))
}
