//! Joining a workspace's people list by an admin's code (the clusters
//! spec, R-CLU-2, D6), standing in for the registry's side of it: who is a
//! member and in what role, the invitation that makes one, a co-member's
//! device list for a reader to verify the list's signers by, and the
//! mailbox the two people's devices run the workspace member pairing
//! through (`gruntas_client::pairing`, kind 2). Membership is the
//! registry's word and protects no key: what the list's readers trust is
//! the list (D4, D7).
//!
//! **Members.** The stand-in has no workspaces of its own: a workspace's
//! owner is the person whose key it derives (`store::workspace_for`), and
//! every other member is one an owner or admin invited by email. A
//! person's email is the stand-in's guess (`auth`), so an invitation names
//! a person once they have a device list here.
//!
//! - `GET  /v1/workspaces/:ws/members` → `{members: [{user_id, email,
//!   name, role}]}`, the owner first, to a member only; `user_id` is null
//!   for an email no person here has yet
//! - `POST /v1/workspaces/:ws/invitations` `{email}`, by the owner or an
//!   admin → `{member}`; inviting a member again answers them as they are
//! - `GET  /v1/workspaces/:ws/device_lists/:user` → a member's device list,
//!   as their own read of it serves it (`devices::show`), to a member only
//!
//! **The mailbox** is the device pairing's (`pairings.rs`): the same five
//! steps, each once and in turn, ten minutes, ended at the first failure
//! and never read again (`410 pairing_gone`). Every call is signed by a
//! device. A is the admin's device that opened it, B the device of the
//! invitee that joined first; nobody else reads it.
//!
//! - `POST /v1/workspaces/:ws/invite_pairing` `{invitee}`, the invitee's
//!   user id, by the owner or an admin → the pairing, `201`; one live per
//!   workspace and invitee, else `409 pairing_open`
//! - `GET  /v1/invite_pairings` → `{invites: [{id, workspace,
//!   workspace_name, inviter, initiator_device, expires_at}]}`: the open
//!   ones waiting for the caller to join
//! - `GET  /v1/invite_pairings/:id`, `DELETE …/:id`, `PUT …/:id/:step`
//!   (`join`, `answer`, `confirmation`, `reply`, `acknowledgement`)
//!
//! **Asking for a code** (the onboarding spec, R-ONB-34): the invitee
//! asks, and an admin's machine opens the pairing above.
//!
//! - `GET  /v1/workspace_invitations` → `{invitations: [{workspace,
//!   workspace_name, admin}]}`: the workspaces the caller was invited to
//! - `POST /v1/workspaces/:ws/join_requests` `{}`, by an invited member
//!   or admin, not the owner → `{request: {id, workspace, expires_at}}`,
//!   one live per workspace and person for ten minutes
//! - the presence refresh's `join_requests` (`waiting_joins`): to the
//!   owner's and admins' devices, while a request lives and no invite
//!   pairing has opened for its person since

use crate::encode::Json;
use crate::errors::{error, invalid, not_found};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::pairings::{self, Pairing, State};
use crate::store::{App, generate_slug, rfc3339_nano};
use std::collections::HashMap;

/// A member as the registry keeps them.
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub email: String,
    /// The person, once one here has the email.
    pub user: Option<String>,
    pub role: &'static str,
}

/// An invite pairing: the mailbox, and whose workspace it lets the joiner
/// into. `pairing.person` is the invitee; `pairing.joiner_key` the device
/// that joined.
pub struct Invite {
    pub pairing: Pairing,
    pub workspace: String,
    pub inviter: String,
}

/// Invite pairings by id.
pub type Invites = HashMap<String, Invite>;

/// A person's ask for a code (R-ONB-34).
pub struct JoinRequest {
    pub id: String,
    pub workspace: String,
    pub person: String,
    pub expires_at: jiff::Timestamp,
    /// An invite pairing opened for its person since: never delivered
    /// again, and asking again makes a new request.
    pub answered: bool,
}

fn email_of(person: &str) -> String {
    format!("{}@example.test", &person[4..12])
}

fn name_of(email: &str) -> String {
    let local = email.split('@').next().unwrap_or(email);
    let mut c = local.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// The person here whose email it is, if any.
fn person_with(s: &crate::sync::SyncStore, email: &str) -> Option<String> {
    s.people
        .keys()
        .find(|p| p.len() >= 12 && email_of(p) == email)
        .cloned()
}

/// The caller's role in `ws`: `owner` for the person whose key derives it.
/// The owner is recorded as a member on their first call.
pub(crate) fn role(s: &mut crate::sync::SyncStore, req: &Req, ws: &str) -> Option<&'static str> {
    let token = crate::auth::token(req).unwrap_or_default();
    let person = crate::store::person_for(&token);
    let w = s.workspaces.entry(ws.to_owned()).or_default();
    if crate::store::workspace_for(&token) == ws {
        if !w.members.iter().any(|m| m.role == "owner") {
            w.members.insert(
                0,
                Member {
                    email: email_of(&person),
                    user: Some(person.clone()),
                    role: "owner",
                },
            );
        }
        return Some("owner");
    }
    let email = email_of(&person);
    let m = w.members.iter_mut().find(|m| m.email == email)?;
    m.user = Some(person);
    Some(m.role)
}

fn member_json(m: &Member) -> Json {
    Json::map([
        ("user_id", Json::opt(m.user.clone())),
        ("email", Json::str(&m.email)),
        ("name", Json::str(name_of(&m.email))),
        ("role", Json::str(m.role)),
    ])
}

fn admin_only() -> Resp {
    error(
        403,
        "not_an_admin",
        "only the workspace's owner or an admin invites",
        None,
    )
}

fn body(req: &mut Req) -> Result<Value, Resp> {
    let raw = pairings::read_body(req)?;
    crate::json::parse(&raw).ok_or_else(crate::errors::bad_request)
}

fn text(v: &Value, k: &str) -> Result<String, Resp> {
    match v.get(k).map(|m| &m.value) {
        Some(Value::Str(s)) if !s.is_empty() && s.len() <= 254 => Ok(s.clone()),
        _ => Err(invalid(k, "must be given")),
    }
}

/// GET /v1/workspaces/:ws/members.
pub fn members(app: &App, req: &Req, ws: &str) -> Resp {
    let mut s = app.lock();
    if role(&mut s.sync, req, ws).is_none() {
        return not_found();
    }
    let people: Vec<String> = s.sync.people.keys().cloned().collect();
    let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
    for m in w.members.iter_mut().filter(|m| m.user.is_none()) {
        m.user = people
            .iter()
            .find(|p| p.len() >= 12 && email_of(p) == m.email)
            .cloned();
    }
    Resp::json(
        200,
        &Json::map([(
            "members",
            Json::Arr(w.members.iter().map(member_json).collect()),
        )]),
    )
}

/// POST /v1/workspaces/:ws/invitations.
pub fn invite(app: &App, req: &mut Req, ws: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let email = text(&body(req)?, "email")?.to_ascii_lowercase();
        if !email.contains('@') {
            return Err(invalid("email", "must be an email address"));
        }
        let mut s = app.lock();
        if !matches!(role(&mut s.sync, req, ws), Some("owner" | "admin")) {
            return Err(admin_only());
        }
        let user = person_with(&s.sync, &email);
        let w = s.sync.workspaces.entry(ws.to_owned()).or_default();
        let at = match w.members.iter().position(|m| m.email == email) {
            Some(i) => i,
            None => {
                w.members.push(Member {
                    email,
                    user: None,
                    role: "member",
                });
                w.members.len() - 1
            }
        };
        if w.members[at].user.is_none() {
            w.members[at].user = user;
        }
        Ok(Resp::json(
            201,
            &Json::map([("member", member_json(&w.members[at]))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/workspaces/:ws/device_lists/:user: a member's device list.
pub fn device_list(app: &App, req: &Req, ws: &str, user: &str) -> Resp {
    let known = {
        let mut s = app.lock();
        role(&mut s.sync, req, ws).is_some()
            && s.sync
                .workspaces
                .get(ws)
                .is_some_and(|w| w.members.iter().any(|m| m.user.as_deref() == Some(user)))
    };
    if !known {
        return not_found();
    }
    let cut = app.lock().sync.device_list_cuts.get(user).copied();
    crate::devices::show_cut(app, req, user, cut)
}

/// POST /v1/workspaces/:ws/invite_pairing, signed by `device`.
pub fn open(app: &App, req: &mut Req, ws: &str, device: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let invitee = text(&body(req)?, "invitee")?;
        let mut s = app.lock();
        let now = s.now();
        if !matches!(role(&mut s.sync, req, ws), Some("owner" | "admin")) {
            return Err(admin_only());
        }
        let token = crate::auth::token(req).unwrap_or_default();
        let inviter = crate::store::person_for(&token);
        let member = s.sync.workspaces.get(ws).is_some_and(|w| {
            w.members
                .iter()
                .any(|m| m.user.as_deref() == Some(invitee.as_str()))
        });
        if !member || invitee == inviter {
            return Err(error(
                404,
                "no_such_member",
                "invite them first: they are not a member of this workspace",
                None,
            ));
        }
        s.sync
            .invites
            .retain(|_, i| i.pairing.expires_at + pairings::GRACE > now);
        if s.sync
            .invites
            .values()
            .any(|i| i.workspace == ws && i.pairing.person == invitee && i.pairing.live_at(now))
        {
            return Err(error(
                409,
                "pairing_open",
                "a code for them is already open — it lapses in 10 minutes",
                None,
            ));
        }
        let name = s
            .sync
            .people
            .get(&inviter)
            .and_then(|p| p.device(device))
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let p = Pairing {
            slug: generate_slug("inv"),
            person: invitee,
            initiator: device.to_owned(),
            initiator_name: name,
            state: State::Open,
            initiator_message: None,
            joiner_message: None,
            joiner_confirmation: None,
            sealed_reply: None,
            joiner_ack: None,
            joiner_key: None,
            telegram_session: None,
            link: None,
            telegram_names: Vec::new(),
            approval_key: None,
            expires_at: now + pairings::LIFETIME,
            order: 0,
        };
        let resp = Resp::json(201, &pairings::serialize(&p));
        for r in s
            .sync
            .join_requests
            .iter_mut()
            .filter(|r| r.workspace == ws && r.person == p.person)
        {
            r.answered = true;
        }
        s.sync.invites.insert(
            p.slug.clone(),
            Invite {
                pairing: p,
                workspace: ws.to_owned(),
                inviter,
            },
        );
        Ok(resp)
    };
    run().unwrap_or_else(|r| r)
}

/// The member `person` is in `ws`, by email.
fn membership<'a>(s: &'a crate::sync::SyncStore, ws: &str, person: &str) -> Option<&'a Member> {
    let email = email_of(person);
    s.workspaces
        .get(ws)?
        .members
        .iter()
        .find(|m| m.email == email)
}

/// `/v1/workspace_invitations`: GET only, signed by a device.
pub fn invitations_route(a: &App, req: &mut Req, m: &str) -> Resp {
    if m != "GET" {
        return error(
            404,
            "no_such_endpoint",
            "No such endpoint. Check the path and the method — GET / lists the versions this API serves.",
            None,
        );
    }
    crate::sync::signed(a, req, |a, req, _| invitations(a, req))
}

/// GET /v1/workspace_invitations: the workspaces the caller was invited
/// to, each with whom to ask.
pub fn invitations(app: &App, req: &Req) -> Resp {
    let token = crate::auth::token(req).unwrap_or_default();
    let (person, own) = (
        crate::store::person_for(&token),
        crate::store::workspace_for(&token),
    );
    let s = app.lock();
    let mut out: Vec<(String, Json)> = s
        .sync
        .workspaces
        .iter()
        .filter(|(ws, _)| {
            **ws != own
                && membership(&s.sync, ws, &person)
                    .is_some_and(|m| matches!(m.role, "member" | "admin"))
        })
        .map(|(ws, w)| {
            let admin = w
                .members
                .iter()
                .find(|m| m.role == "owner")
                .map(|m| name_of(&m.email))
                .unwrap_or_default();
            (
                ws.clone(),
                Json::map([
                    ("workspace", Json::str(ws)),
                    ("workspace_name", Json::str("Local workspace")),
                    ("admin", Json::str(admin)),
                ]),
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Resp::json(
        200,
        &Json::map([(
            "invitations",
            Json::Arr(out.into_iter().map(|(_, j)| j).collect()),
        )]),
    )
}

fn request_json(r: &JoinRequest) -> Json {
    Json::map([
        ("id", Json::str(&r.id)),
        ("workspace", Json::str(&r.workspace)),
        ("expires_at", Json::str(rfc3339_nano(r.expires_at))),
    ])
}

/// POST /v1/workspaces/:ws/join_requests: a member asks for a code.
pub fn request_join(app: &App, req: &Req, ws: &str) -> Resp {
    let mut s = app.lock();
    let now = s.now();
    if !matches!(role(&mut s.sync, req, ws), Some("member" | "admin")) {
        return not_found();
    }
    let person = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
    // An answered request is over: a person asking again (a mistyped code,
    // a lapsed one) gets a new one, which the admins' machines take up anew.
    s.sync
        .join_requests
        .retain(|r| r.expires_at > now && !(r.answered && r.workspace == ws && r.person == person));
    if let Some(r) = s
        .sync
        .join_requests
        .iter()
        .find(|r| r.workspace == ws && r.person == person)
    {
        return Resp::json(200, &Json::map([("request", request_json(r))]));
    }
    let r = JoinRequest {
        id: generate_slug("jrq"),
        workspace: ws.to_owned(),
        person,
        expires_at: now + pairings::LIFETIME,
        answered: false,
    };
    let resp = Resp::json(201, &Json::map([("request", request_json(&r))]));
    s.sync.join_requests.push(r);
    resp
}

/// The live requests `person` answers as an owner or admin of their
/// workspace, for the presence refresh: none once an invite pairing has
/// opened for the asker.
pub fn waiting_joins(s: &crate::sync::SyncStore, person: &str, now: jiff::Timestamp) -> Json {
    let out = s
        .join_requests
        .iter()
        .filter(|r| r.expires_at > now && !r.answered)
        .filter(|r| {
            s.workspaces.get(&r.workspace).is_some_and(|w| {
                w.members.iter().any(|m| {
                    m.user.as_deref() == Some(person) && matches!(m.role, "owner" | "admin")
                })
            })
        })
        .map(|r| {
            let email = email_of(&r.person);
            Json::map([
                ("id", Json::str(&r.id)),
                ("workspace", Json::str(&r.workspace)),
                ("workspace_name", Json::str("Local workspace")),
                ("user", Json::str(&r.person)),
                ("name", Json::str(name_of(&email))),
                ("email", Json::str(email)),
                ("expires_at", Json::str(rfc3339_nano(r.expires_at))),
            ])
        })
        .collect();
    Json::Arr(out)
}

/// `/v1/invite_pairings/…`, every call signed by a device.
pub fn route(a: &App, req: &mut Req, m: &str, rest: &[&str]) -> Resp {
    match (m, rest) {
        ("GET", []) => crate::sync::signed(a, req, |a, req, _| waiting(a, req)),
        ("GET", [id]) => crate::sync::signed(a, req, |a, _, by| show(a, id, by)),
        ("DELETE", [id]) => crate::sync::signed(a, req, |a, _, by| destroy(a, id, by)),
        ("PUT", [id, step]) => {
            crate::sync::signed(a, req, |a, req, by| self::step(a, req, id, step, by))
        }
        _ => error(
            404,
            "no_such_endpoint",
            "No such endpoint. Check the path and the method — GET / lists the versions this API serves.",
            None,
        ),
    }
}

/// GET /v1/invite_pairings: the open ones waiting for the caller.
pub fn waiting(app: &App, req: &Req) -> Resp {
    let person = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
    let s = app.lock();
    let now = s.now();
    let open = s
        .sync
        .invites
        .values()
        .filter(|i| {
            i.pairing.person == person
                && i.pairing.state == State::Open
                && i.pairing.joiner_message.is_none()
                && i.pairing.expires_at > now
        })
        .map(|i| {
            Json::map([
                ("id", Json::str(&i.pairing.slug)),
                ("workspace", Json::str(&i.workspace)),
                ("workspace_name", Json::str("Local workspace")),
                ("inviter", Json::str(&i.inviter)),
                (
                    "initiator_device",
                    Json::map([
                        ("id", Json::str(&i.pairing.initiator)),
                        ("name", Json::str(&i.pairing.initiator_name)),
                    ]),
                ),
                ("expires_at", Json::str(rfc3339_nano(i.pairing.expires_at))),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("invites", Json::Arr(open))]))
}

/// Whether `device` is a party: the device that opened it, or the one
/// that joined.
fn party(i: &Invite, device: &str) -> bool {
    i.pairing.initiator == device || i.pairing.joiner_key.as_deref() == Some(device)
}

fn find<'a>(
    s: &'a mut crate::sync::SyncStore,
    id: &str,
    device: &str,
) -> Result<&'a mut Invite, Resp> {
    s.invites
        .get_mut(id)
        .filter(|i| party(i, device))
        .ok_or_else(not_found)
}

/// GET /v1/invite_pairings/:id, signed by a party.
pub fn show(app: &App, id: &str, device: &str) -> Resp {
    let mut s = app.lock();
    let now = s.now();
    let i = match find(&mut s.sync, id, device) {
        Ok(i) => i,
        Err(r) => return r,
    };
    if i.pairing.gone(now) {
        i.pairing.state = State::Dead;
        return pairings::gone(id);
    }
    Resp::json(200, &pairings::serialize(&i.pairing))
}

/// DELETE /v1/invite_pairings/:id: either side's failure, for good.
pub fn destroy(app: &App, id: &str, device: &str) -> Resp {
    let mut s = app.lock();
    let now = s.now();
    let i = match find(&mut s.sync, id, device) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let ended = i.pairing.gone(now) || i.pairing.state == State::Done;
    i.pairing.state = State::Dead;
    if ended {
        pairings::gone(id)
    } else {
        Resp::empty(204)
    }
}

/// PUT /v1/invite_pairings/:id/:step, signed by `device`: in turn and from
/// its side, else the pairing is dead.
pub fn step(app: &App, req: &mut Req, id: &str, step: &str, device: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let (field, max, initiator) = match step {
            "join" => ("joiner_message", 128, false),
            "answer" => ("initiator_message", pairings::MAX_MESSAGE_BYTES, true),
            "confirmation" => (
                "joiner_confirmation",
                pairings::MAX_CONFIRMATION_BYTES,
                false,
            ),
            "reply" => ("sealed_reply", pairings::MAX_REPLY_BYTES, true),
            "acknowledgement" => ("joiner_ack", pairings::MAX_ACK_BYTES, false),
            _ => return Err(not_found()),
        };
        let raw = pairings::read_body(req)?;
        let bytes = pairings::blob(&raw, field, max)?;
        let person = crate::store::person_for(&crate::auth::token(req).unwrap_or_default());
        let mut s = app.lock();
        let now = s.now();
        let i = s.sync.invites.get_mut(id).ok_or_else(not_found)?;
        // The join is the invitee's first device to come; every later step
        // is a party's.
        let joining = field == "joiner_message" && i.pairing.person == person;
        if !joining && !party(i, device) {
            return Err(not_found());
        }
        let from_side = if initiator {
            i.pairing.initiator == device
        } else {
            joining || i.pairing.joiner_key.as_deref() == Some(device)
        };
        pairings::advance(&mut i.pairing, now, from_side, field, bytes, device)
    };
    run().unwrap_or_else(|r| r)
}
