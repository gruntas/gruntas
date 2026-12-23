//! Keys, the key self-check, and the browser login: `/v1/key`, the CLI
//! authorizations, and the `/_approve` pages that stand in for the real
//! approval screen.

use crate::encode::Json;
use crate::errors::{error, invalid, unauthorized};
use crate::http::{Req, Resp};
use crate::page::{escape, page};
use crate::store::{
    App, Authorization, BUSINESS_PLAN_KEY_MARKER, CLI_AUTHORIZATION_GRACE,
    CLI_AUTHORIZATION_INTERVAL, CLI_AUTHORIZATION_LIFETIME, ENDING_PLAN_KEY_MARKER,
    FREE_PLAN_KEY_MARKER, MEMBER_KEY_MARKER, SERVICE_KEY_MARKER, generate_code, generate_slug,
    person_for, random_token, rfc3339, sha256_hex, token_base, workspace_for,
};
use std::sync::Arc;

const PENDING: &str = "pending";
const APPROVED: &str = "approved";
const DENIED: &str = "denied";
/// The longest machine name a login takes, as the registry's BrowserLogin.
const MACHINE_MAX: usize = 64;

fn bearer(header: &str) -> Option<String> {
    let b = header.as_bytes();
    if b.len() <= 7 || !b[..7].eq_ignore_ascii_case(b"bearer ") {
        return None;
    }
    let token = String::from_utf8_lossy(&b[7..]).trim().to_owned();
    (!token.is_empty()).then_some(token)
}

/// The workspace a request acts in, empty for a keyless one. A malformed
/// Authorization header is a 401 rather than a fall back to anonymous, which
/// would hand an ephemeral artifact to a client that asked for an owned one.
pub fn authenticate(req: &Req) -> Result<String, Resp> {
    match req.header("Authorization") {
        None | Some("") => Ok(String::new()),
        Some(h) => bearer(h)
            .map(|t| workspace_for(&t))
            .ok_or_else(unauthorized),
    }
}

/// [`authenticate`] for the endpoints that cannot work without a key.
pub fn require_key(req: &Req) -> Result<String, Resp> {
    req.header("Authorization")
        .and_then(bearer)
        .map(|t| workspace_for(&t))
        .ok_or_else(unauthorized)
}

/// The request's bearer token, if it sent one that parses.
pub fn token(req: &Req) -> Option<String> {
    req.header("Authorization").and_then(bearer)
}

/// Whether the request's key belongs to a free workspace.
pub fn free_plan(req: &Req) -> bool {
    req.header("Authorization")
        .and_then(bearer)
        .is_some_and(|t| t.contains(FREE_PLAN_KEY_MARKER))
}

/// Whether the request's key is a service key rather than a person's. Read
/// from the key up to its `#`, so a device's name never makes it one.
pub fn service_key(req: &Req) -> bool {
    token(req).is_some_and(|t| token_base(&t).contains(SERVICE_KEY_MARKER))
}

/// How many machines the key's person may run sessions on (R-SYNC-13), by
/// the key's plan: the stand-in's person belongs to one workspace, so its
/// plan is their best. None is Business's, unlimited.
pub fn machine_limit(req: &Req) -> Option<(&'static str, usize)> {
    let t = token(req).unwrap_or_default();
    let t = token_base(&t);
    if t.contains(FREE_PLAN_KEY_MARKER) {
        Some(("free", 2))
    } else if t.contains(BUSINESS_PLAN_KEY_MARKER) {
        None
    } else {
        Some(("pro", 10))
    }
}

/// When every paid plan the stand-in reports renews or ends.
const PLAN_DATE: &str = "2026-12-19T00:00:00Z";

/// POST /_key/hostile?user_id=<id>: the stand-in names every key's person
/// `id`, as a registry lying about whose key it is would, and takes a path
/// naming it as the key's own; no parameter, it tells the truth again.
pub fn hostile(app: &App, req: &Req) -> Resp {
    let id = req.query_get("user_id");
    app.lock().sync.key_person = (!id.is_empty()).then_some(id);
    Resp::empty(204)
}

/// The key self-check. Any bearer token resolves to the workspace the
/// artifact endpoints derive, so `auth verify` and a push agree.
pub fn show_key(app: &App, req: &Req) -> Resp {
    let Some(token) = req.header("Authorization").and_then(bearer) else {
        return unauthorized();
    };
    let plan = if token.contains(FREE_PLAN_KEY_MARKER) {
        "free"
    } else if token.contains(BUSINESS_PLAN_KEY_MARKER) {
        "business"
    } else {
        "pro"
    };
    let mut body = vec![
        // Derived, never the token itself: a key ID ends up in logs.
        (
            "key_id",
            Json::str(format!("key_{}", &sha256_hex(token.as_bytes())[..8])),
        ),
        ("name", Json::str("local")),
        ("workspace", Json::str(workspace_for(&token))),
        ("workspace_name", Json::str("Local workspace")),
        // The person the key speaks for, which a pairing binds (devices.md
        // → Adding a device). The registry's KeySerializer has no such
        // field yet; this is the stand-in's guess at it.
        (
            "user_id",
            Json::str(
                app.lock()
                    .sync
                    .key_person
                    .clone()
                    .unwrap_or_else(|| person_for(&token)),
            ),
        ),
        // Their email, which the new machine names them by; the stand-in
        // has none, so it makes one of the person's id. Also a guess at a
        // field KeySerializer lacks.
        (
            "email",
            Json::str(format!("{}@example.test", &person_for(&token)[4..12])),
        ),
        ("plan", Json::str(plan)),
    ];
    // Who may manage the plan, as the registry's KeySerializer gives it: an
    // owner learns when a paid plan renews or ends, a member who to ask.
    if token.contains(MEMBER_KEY_MARKER) {
        body.push(("can_manage_billing", Json::Raw("false".into())));
        body.push((
            "billing_contacts",
            Json::Arr(vec![Json::str("owner@example.test")]),
        ));
    } else {
        // Both dates always, as the registry sends them: null on Free, and
        // on a paid plan exactly one set. A fixed date, so output that
        // shows it (the golden cases) does not move with the real clock.
        let at = (plan != "free").then(|| PLAN_DATE.to_string());
        let (renews, ends) = if token.contains(ENDING_PLAN_KEY_MARKER) {
            (None, at)
        } else {
            (at, None)
        };
        body.push(("can_manage_billing", Json::Raw("true".into())));
        body.push(("plan_renews_at", Json::opt(renews)));
        body.push(("plan_ends_at", Json::opt(ends)));
    }
    // The person's machine limit and their 30-day set (the clusters spec,
    // D17, R-CLU-23), by device id; a service key has no person.
    if !service_key(req) {
        let s = app.lock();
        let counted = crate::sync::machines(
            &s.sync,
            &person_for(&self::token(req).unwrap_or_default()),
            s.now(),
        )
        .into_iter()
        .map(|d| Json::str(&d.id))
        .collect();
        let limit = machine_limit(req).map_or(Json::Null, |(_, n)| {
            Json::Int(i64::try_from(n).unwrap_or(i64::MAX))
        });
        body.push((
            "machine_limit",
            Json::map([("limit", limit), ("counted", Json::Arr(counted))]),
        ));
    }
    Resp::json(
        200,
        &Json::map_of(body.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
    )
}

/// Opens a browser login and answers both halves. No Idempotency-Key: a lost
/// response means nobody saw the code, so the login charges nothing and lapses.
pub fn create_cli_authorization(app: &App, req: &Req, site: &str) -> Resp {
    // What the login is for, for the approval page to name; one the
    // stand-in does not know reads as a plain login, as an older registry
    // ignores it.
    let action = match req.query_get("action").as_str() {
        a @ ("start_over" | "remove_device" | "replace_kit") => a.to_string(),
        _ => "login".to_string(),
    };
    // The machine the terminal says it is, refused as the registry refuses
    // it: it is printed on the approval page and names the key.
    let machine = req.query_get("machine");
    if machine.chars().count() > MACHINE_MAX {
        return invalid(
            "machine",
            &format!("is too long (maximum is {MACHINE_MAX} characters)"),
        );
    }
    if machine.chars().any(char::is_control) {
        return invalid("machine", "is invalid");
    }
    let mut s = app.lock();
    // Swept here, the only moment the set grows, and only past a grace period
    // so a late poll still hears `410 expired` rather than `404`.
    let at = s.now();
    s.authorizations
        .retain(|_, a| at <= a.created_at + CLI_AUTHORIZATION_LIFETIME + CLI_AUTHORIZATION_GRACE);
    let code = loop {
        let code = generate_code();
        if !s.authorizations.values().any(|a| a.code == code) {
            break code;
        }
    };
    let auth = Authorization {
        slug: generate_slug("aut"),
        code,
        state: PENDING,
        created_at: at,
        token: String::new(),
        key_id: String::new(),
        workspace: String::new(),
        spent: false,
        action,
        machine,
        device: String::new(),
    };
    let body = Json::map([
        ("slug", Json::str(&auth.slug)),
        ("state", Json::str(auth.state)),
        ("code", Json::str(&auth.code)),
        // Only the code travels in the URL; the slug collects the key. The
        // alphabet needs no escaping.
        (
            "verification_url",
            Json::str(format!(
                "{site}/_approve/cli/authorizations/new?code={}",
                auth.code
            )),
        ),
        ("interval", Json::Int(CLI_AUTHORIZATION_INTERVAL)),
        (
            "expires_at",
            Json::str(rfc3339(auth.created_at + CLI_AUTHORIZATION_LIFETIME)),
        ),
        ("action", Json::str(&auth.action)),
    ]);
    s.authorizations.insert(auth.slug.clone(), auth);
    Resp::json(201, &body)
}

/// The CLI's poll, and the only way the key is handed over — once. Spent is
/// checked before expiry, because a key collected and then lapsed is still on
/// somebody's disk; expiry before state, so a late approval reads as lapsed.
///
/// The token is taken out under the lock, and put back if the response could
/// not be written. Best-effort, as it is in Go and in the real registry: a
/// write handed to the kernel counts as delivered.
pub fn show_cli_authorization(app: &Arc<App>, req: &Req, slug: &str) -> Resp {
    let mut s = app.lock();
    let (expired, bound) = match s.authorizations.get(slug) {
        None => return error(404, "not_found", "No such authorization.", None),
        Some(a) if a.spent => {
            return error(
                410,
                "spent",
                "This authorization's key has already been collected, and no copy was kept.",
                None,
            );
        }
        Some(a) => (
            s.authorization_expired(a),
            (!a.device.is_empty()).then(|| (a.device.clone(), person_for(&a.token))),
        ),
    };
    if expired {
        return error(410, "expired", "This authorization has expired.", None);
    }
    // Approved by a listed machine for one device: only a read that device
    // signs, with the key it is listed under, collects. The slug alone
    // collects nothing.
    if let Some((device, person)) = bound
        && let Err(r) = signed_by_listed(&mut s, req, &device, &person)
    {
        return r;
    }
    let a = s.authorizations.get_mut(slug).unwrap();
    let mut body = vec![
        ("slug", Json::str(&a.slug)),
        ("state", Json::str(a.state)),
        (
            "expires_at",
            Json::str(rfc3339(a.created_at + CLI_AUTHORIZATION_LIFETIME)),
        ),
    ];
    let delivering = a.state == APPROVED;
    if delivering {
        body.push(("token", Json::str(&a.token)));
        body.push(("key_id", Json::str(&a.key_id)));
        body.push(("workspace", Json::str(&a.workspace)));
        body.push(("workspace_name", Json::str("Local workspace")));
    }
    let mut resp = Resp::json(
        200,
        &Json::map_of(body.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
    );
    if delivering {
        let token = std::mem::take(&mut a.token);
        a.spent = true;
        let (app, slug) = (Arc::clone(app), slug.to_owned());
        resp.undo = Some(Box::new(move || {
            if let Some(a) = app.lock().authorizations.get_mut(&slug) {
                a.token = token;
                a.spent = false;
            }
        }));
    }
    resp
}

/// A waiting login's code and the machine it named.
fn pending_code(app: &App, code: &str) -> Option<(String, String)> {
    let s = app.lock();
    let a = s
        .authorizations
        .values()
        .find(|a| !code.is_empty() && a.code == code)?;
    (a.state == PENDING && !s.authorization_expired(a)).then(|| (a.code.clone(), a.machine.clone()))
}

/// Where a person confirms the code. A code matching no waiting login is
/// refused outright rather than shown with buttons that would 404 once pressed.
pub fn cli_authorization_page(app: &App, req: &Req) -> Resp {
    let Some((code, machine)) = pending_code(app, &req.query_get("code")) else {
        return Resp::html(
            404,
            page(
                "No such login",
                &[],
                "<p>No login is waiting on that code.</p>",
            ),
        );
    };
    let form = |action: &str, label: &str| {
        format!(
            "<form method=\"post\" action=\"/_approve/cli/authorizations/{code}/{action}\"><button type=\"submit\">{label}</button></form>"
        )
    };
    let who = if machine.trim().is_empty() {
        "A terminal".to_string()
    } else {
        format!("A terminal on {}", escape(&machine))
    };
    let body = format!(
        "<p>{who} asked to sign in. Approve it only if this code is the one it printed.</p>\n<p><strong>{}</strong></p>\n{}\n{}",
        escape(&code),
        form("approval", "Approve"),
        form("denial", "Deny"),
    );
    Resp::html(200, page("Approve this login", &[], &body))
}

/// What the two buttons post to. Approving mints the key, derived from its own
/// token exactly as `/v1/key` derives one — and nothing here carries it: it
/// goes to whoever holds the slug. Approved by a person signed in (the
/// stand-in's session is a key that speaks for no device, sent along), the
/// key is that person's, in their workspace: a first-ever machine signs in
/// to the account that claimed its add link (the onboarding-link spec, D12).
pub fn decide_cli_authorization(app: &App, req: &Req, code: &str, approve: bool) -> Resp {
    let session = token(req);
    let mut s = app.lock();
    let Some(slug) = s
        .authorizations
        .values()
        .find(|a| !code.is_empty() && a.code == code)
        .map(|a| a.slug.clone())
    else {
        return error(404, "not_found", "No such authorization.", None);
    };
    if s.authorization_expired(&s.authorizations[&slug]) {
        return error(410, "expired", "This authorization has expired.", None);
    }
    let store = &mut *s;
    let a = store.authorizations.get_mut(&slug).unwrap();
    if a.state != PENDING {
        return error(
            409,
            "already_decided",
            "This authorization was already answered.",
            None,
        );
    }
    let decision = if approve {
        a.state = APPROVED;
        let random = &random_token()[..32];
        a.token = match &session {
            Some(t) => format!("{}#{random}", token_base(t)),
            None => format!("krowk_sk_{random}"),
        };
        a.key_id = format!("key_{}", &sha256_hex(a.token.as_bytes())[..8]);
        a.workspace = workspace_for(&a.token);
        APPROVED
    } else {
        a.state = DENIED;
        DENIED
    };
    Resp::html(
        200,
        page(
            &format!("Login {decision}"),
            &[],
            &format!("<p>Login {decision}. Back to your terminal.</p>"),
        ),
    )
}

/// A read signed by `device`, as `person` lists it.
fn signed_by_listed(
    s: &mut crate::store::Store,
    req: &Req,
    device: &str,
    person: &str,
) -> Result<(), Resp> {
    let (signer, at, signature) = crate::sync::signature_headers(req)?;
    if signer != device {
        return Err(error(
            403,
            "device_mismatch",
            &format!("this sign-in was approved for device {device}, not {signer}"),
            None,
        ));
    }
    let key = s
        .sync
        .people
        .get(person)
        .and_then(|p| p.device(device))
        .filter(|d| d.active())
        .map(|d| d.signing_key)
        .ok_or_else(unauthorized)?;
    crate::sync::check_signature(&mut s.sync, req, &signer, &at, &signature, &key, b"")
}

/// The longest an approval may be good for, past the registry's clock:
/// `enrol::APPROVAL_LIFETIME` and a minute of skew.
const APPROVAL_HORIZON: i64 = gruntas_client::enrol::APPROVAL_LIFETIME as i64 + 60;

/// POST /v1/cli/authorizations/approval (way A, D15, R-ONB-26): a listed
/// machine approves another machine's keyless sign-in by its code, for one
/// device. Refused unless the request is signed by a machine-kind device on
/// the caller's list; the device it names is listed, active and
/// machine-kind; and the body's own signature, by the signing device, is
/// over `enrol::approval_message` with the caller's workspace and an expiry
/// at most ten minutes away. The key is minted in the approver's
/// workspace, for the named device alone to collect.
pub fn approve_cli_authorization(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 16)
            .map_err(|_| crate::errors::bad_request())?;
        let mut s = app.lock();
        let who = crate::devices::caller_of(&s.sync, req)?;
        let signer = crate::devices::signed_device(&mut s.sync, req, &who, &body)?;
        let person = s.sync.people.get(&who.person).ok_or_else(unauthorized)?;
        let approver = person.device(&signer).ok_or_else(unauthorized)?;
        if approver.kind != "device" {
            return Err(error(
                403,
                "approver_not_a_machine",
                "only a machine on your device list approves another machine's sign-in",
                None,
            ));
        }
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let f = v.fields();
        let text = |name: &str| match f.get_value(name) {
            Some(crate::json::Value::Str(t)) if !t.is_empty() => Ok(t.clone()),
            _ => Err(invalid(name, "is required")),
        };
        let (code, device, signature) = (
            text("code")?,
            text("device")?.to_ascii_lowercase(),
            text("signature")?,
        );
        let expires_at: i64 = match f.get_value("expires_at") {
            Some(crate::json::Value::Num(n)) => n
                .parse()
                .map_err(|_| invalid("expires_at", "must be Unix seconds"))?,
            _ => return Err(invalid("expires_at", "must be Unix seconds")),
        };
        let listed = person
            .device(&device)
            .filter(|d| d.active())
            .ok_or_else(|| {
                error(
                    422,
                    "device_not_listed",
                    "the device to approve is not on your device list",
                    None,
                )
            })?;
        if listed.kind != "device" {
            return Err(error(
                403,
                "device_not_a_machine",
                "only a machine-kind device collects a sign-in another machine approved",
                None,
            ));
        }
        let now = s.now().as_second();
        if expires_at <= now || expires_at > now + APPROVAL_HORIZON {
            return Err(invalid("expires_at", "must be within the next ten minutes"));
        }
        let token = token(req).unwrap_or_default();
        let workspace = workspace_for(&token);
        let id = gruntas_client::e2e::DeviceId::parse(&device)
            .ok_or_else(|| invalid("device", "is not a device id"))?;
        let signature =
            crate::sync::unhex(&signature).ok_or_else(|| invalid("signature", "must be hex"))?;
        let signing = gruntas_client::e2e::SigningPublic(approver.signing_key);
        if !gruntas_client::enrol::verify_approval(
            &signing,
            &signature,
            &code,
            id,
            &workspace,
            expires_at as u64,
        ) {
            return Err(error(
                401,
                "approval_invalid",
                &format!(
                    "the approval is not device {signer}'s over this code, device, workspace and expiry"
                ),
                None,
            ));
        }
        let slug = s
            .authorizations
            .values()
            .find(|a| a.code == code)
            .map(|a| a.slug.clone())
            .ok_or_else(|| error(404, "not_found", "No such authorization.", None))?;
        if s.authorization_expired(&s.authorizations[&slug]) {
            return Err(error(
                410,
                "expired",
                "This authorization has expired.",
                None,
            ));
        }
        let a = s.authorizations.get_mut(&slug).unwrap();
        if a.state != PENDING {
            return Err(error(
                409,
                "already_decided",
                "This authorization was already answered.",
                None,
            ));
        }
        a.state = APPROVED;
        a.token = format!("{}#{}", token_base(&token), &random_token()[..32]);
        a.key_id = format!("key_{}", &sha256_hex(a.token.as_bytes())[..8]);
        a.workspace = workspace;
        a.device = device;
        Ok(Resp::json(
            200,
            &Json::map([("slug", Json::str(&a.slug)), ("state", Json::str(APPROVED))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}
