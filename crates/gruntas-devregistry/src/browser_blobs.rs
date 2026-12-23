//! A browser's restore blob (the onboarding-link spec, D11, R-ONB2-15,
//! R-ONB2-18), as `gruntas-core/tests/fixtures/add_link_wire.json` pins it
//! for the registry (gruntas/cloud C03) and this stand-in alike:
//!
//!   PUT    /v1/browser_blobs/:credential_id   the person's session or a
//!                                             browser device of theirs
//!   GET    /v1/browser_blobs/:credential_id   keyless: the passkey's
//!                                             credential id is the capability
//!   DELETE /v1/browser_blobs/:credential_id   as PUT
//!
//! The blob is sealed by the browser under its passkey, over the browser's
//! keys and the device list's head; the registry holds bytes it can't open,
//! by the credential id, at most 4096 of them, one person's per id, at most
//! eight a person. The registry takes only the id of a passkey registered to
//! the caller, and drops a blob when its passkey is unregistered or the
//! browser device that signed its PUT is removed from the list (a blob the
//! session alone wrote goes with its passkey only), so the cap counts live
//! browsers; the
//! stand-in has no passkeys, so it does neither. Its
//! "session" is a key that speaks for no device: the registry's is the
//! person's signed-in web session, never an API key, and same-origin only.

use crate::devices::{caller_of, signed_device};
use crate::encode::Json;
use crate::errors::{error, invalid, not_found};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, rfc3339_nano};
use crate::sync::{SyncStore, blob};
use jiff::Timestamp;

/// The most sealed bytes a blob holds.
pub const MAX_SEALED: usize = 4096;
/// A WebAuthn credential id is 16 to 1023 bytes: 22 to 1364 in base64url.
const MAX_CREDENTIAL_ID: usize = 1364;
const MIN_CREDENTIAL_ID: usize = 22;
/// The most blobs one person keeps.
const MAX_PER_PERSON: usize = 8;

#[derive(Clone)]
pub struct BrowserBlob {
    pub person: String,
    pub sealed: Vec<u8>,
    pub updated_at: Timestamp,
}

fn credential_id(id: &str) -> Result<(), Resp> {
    let ok = (MIN_CREDENTIAL_ID..=MAX_CREDENTIAL_ID).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(invalid(
            "credential_id",
            "must be a passkey credential id in unpadded base64url",
        ))
    }
}

/// The person a write speaks for: their session (a key that speaks for no
/// device), or a browser device of theirs signing. A machine never writes.
fn writer(s: &mut SyncStore, req: &Req, body: &[u8]) -> Result<String, Resp> {
    let who = caller_of(s, req)?;
    let not_a_browser = || {
        error(
            403,
            "not_a_browser",
            "only your session or a browser on your device list keeps a restore blob",
            None,
        )
    };
    if req.header("X-Krowk-Device").is_none() {
        return if s.bindings.contains_key(&who.key) {
            Err(not_a_browser())
        } else {
            Ok(who.person)
        };
    }
    let device = signed_device(s, req, &who, body)?;
    match s.people.get(&who.person).and_then(|p| p.device(&device)) {
        Some(d) if d.kind == "browser" => Ok(who.person),
        _ => Err(not_a_browser()),
    }
}

fn serialize(id: &str, b: &BrowserBlob) -> Json {
    Json::map([(
        "browser_blob",
        Json::map([
            ("credential_id", Json::str(id)),
            ("sealed", Json::str(gruntas_client::e2e::hex(&b.sealed))),
            ("updated_at", Json::str(rfc3339_nano(b.updated_at))),
        ]),
    )])
}

fn put(app: &App, req: &mut Req, id: &str) -> Result<Resp, Resp> {
    let body = req
        .read_body(1 << 16)
        .map_err(|_| crate::errors::bad_request())?;
    let mut s = app.lock();
    let now = s.now();
    let person = writer(&mut s.sync, req, &body)?;
    credential_id(id)?;
    let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
    let sealed = match v
        .get("browser_blob")
        .and_then(|b| b.value.get("sealed"))
        .map(|m| &m.value)
    {
        Some(Value::Str(h)) if !h.is_empty() => blob("sealed", h, None, Some(MAX_SEALED))?,
        Some(Value::Str(_)) => return Err(invalid("sealed", "can't be empty")),
        _ => return Err(invalid("sealed", "must be hex")),
    };
    match s.sync.browser_blobs.get(id) {
        Some(b) if b.person != person => {
            return Err(error(
                409,
                "credential_taken",
                "another account keeps a restore blob under this credential id",
                None,
            ));
        }
        Some(_) => {}
        None if s
            .sync
            .browser_blobs
            .values()
            .filter(|b| b.person == person)
            .count()
            >= MAX_PER_PERSON =>
        {
            return Err(error(
                409,
                "too_many_blobs",
                &format!(
                    "an account keeps at most {MAX_PER_PERSON} restore blobs — remove a browser you no longer use first"
                ),
                None,
            ));
        }
        None => {}
    }
    let b = BrowserBlob {
        person,
        sealed,
        updated_at: now,
    };
    let resp = Resp::json(200, &serialize(id, &b));
    s.sync.browser_blobs.insert(id.to_owned(), b);
    Ok(resp)
}

fn destroy(app: &App, req: &mut Req, id: &str) -> Result<Resp, Resp> {
    let body = req
        .read_body(1 << 16)
        .map_err(|_| crate::errors::bad_request())?;
    let mut s = app.lock();
    let person = writer(&mut s.sync, req, &body)?;
    if !s
        .sync
        .browser_blobs
        .get(id)
        .is_some_and(|b| b.person == person)
    {
        return Err(not_found());
    }
    s.sync.browser_blobs.remove(id);
    Ok(Resp::empty(204))
}

pub fn route(app: &App, req: &mut Req, m: &str, id: &str) -> Option<Resp> {
    let r = match m {
        "PUT" => put(app, req, id),
        "GET" | "HEAD" => {
            let mut s = app.lock();
            let now = s.now();
            // A miss alone is counted against the caller's IP.
            if let Some(b) = s.sync.browser_blobs.get(id) {
                return Some(Resp::json(200, &serialize(id, b)));
            }
            if let Err(r) = crate::sync::burst_under(
                &mut s.sync,
                &format!("ip:{}", req.remote),
                "browser_blob_misses",
                now,
                crate::pairing_links::KEYLESS_MISSES_PER_MINUTE,
            ) {
                return Some(r);
            }
            Err(not_found())
        }
        "DELETE" => destroy(app, req, id),
        _ => return None,
    };
    Some(r.unwrap_or_else(|r| r))
}
