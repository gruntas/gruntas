//! The person's consent to going through Telegram (GDPR Article 49(1)(a),
//! 7(1)), standing in for the registry's route: rings and the chat reach a
//! paired phone through Telegram Messenger Inc., outside the EEA, on that
//! consent alone.
//!
//! - `PUT /v1/users/:user_id/telegram_consent` with `{"telegram_consent":
//!   {"version": …}}`, signed by one of the person's machines (a browser
//!   device is 403: consent is given at a terminal): recorded, given now by
//!   that machine, any withdrawal cleared, answered 200 `{"telegram_consent":
//!   {"version", "given_at", "device"}}`. A version it doesn't know is 422
//!   `telegram_consent_version`.
//! - Binding a Telegram account — here, the Mini App's `join` on a pairing
//!   `gruntas telegram` opened (`pairings::telegram_step`) — without consent
//!   given and not withdrawn is 409 `telegram_consent_required`.
//! - Withdrawn, never deleted, when the binding goes: the last Telegram
//!   device taken off the list, or the list started over
//!   (`devices::append`). The record stays, as the registry keeps it until
//!   the account goes.
//!
//! The stand-in delivers nothing to Telegram, so it has no deliveries to
//! hold back. Stand-in only: `GET /_telegram_consent` shows every record;
//! `PUT /_telegram_consent/outage` with `{"gone": true}` answers the route
//! 404, as a registry from before it does, until `false`; with
//! `{"first_only": true}` it knows only the first wording, as a registry
//! from before the second.

use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::store::{App, rfc3339_nano};
use crate::sync::SyncStore;
use jiff::Timestamp;

/// The consent texts' versions the stand-in knows, as the registry does.
pub const VERSIONS: [&str; 2] = [
    "telegram-transfer/2026-12-14",
    "telegram-transfer/2026-12-20",
];

/// The person's consent as recorded: the latest yes, and its withdrawal.
#[derive(Clone, Debug, Default)]
pub struct Consent {
    pub version: String,
    pub given_at: Option<Timestamp>,
    /// The machine that gave it.
    pub device: String,
    pub withdrawn_at: Option<Timestamp>,
}

/// What the stand-in keeps: person → their consent, and the route's state.
#[derive(Clone, Debug, Default)]
pub struct Consents {
    pub by_person: std::collections::HashMap<String, Consent>,
    /// A registry from before the route: it answers 404.
    pub gone: bool,
    /// A registry from before the second wording: it knows only the first.
    pub first_only: bool,
}

/// A Telegram device: a browser the Mini App named (D2).
pub fn is_telegram(d: &crate::devices::Listed) -> bool {
    d.kind == "browser" && d.name.starts_with("Telegram on ")
}

/// Given, and not withdrawn since.
pub fn active(s: &SyncStore, person: &str) -> bool {
    s.telegram_consents
        .by_person
        .get(person)
        .is_some_and(|c| c.given_at.is_some() && c.withdrawn_at.is_none())
}

/// The refusal of a binding without active consent.
pub fn required() -> Resp {
    error(
        409,
        "telegram_consent_required",
        "Say yes to going through Telegram first: run `gruntas telegram` on one of your machines (gruntas 2026.12.25 or later).",
        None,
    )
}

/// Marks the person's consent withdrawn, once, keeping the record.
pub fn withdraw(s: &mut SyncStore, person: &str, now: Timestamp) {
    if let Some(c) = s.telegram_consents.by_person.get_mut(person)
        && c.withdrawn_at.is_none()
    {
        c.withdrawn_at = Some(now);
    }
}

fn serialize(c: &Consent) -> Json {
    Json::map([
        ("version", Json::str(&c.version)),
        (
            "given_at",
            c.given_at
                .map_or(Json::Null, |t| Json::str(rfc3339_nano(t))),
        ),
        ("device", Json::str(&c.device)),
    ])
}

/// PUT /v1/users/:user_id/telegram_consent, signed by `by`.
pub fn put(app: &App, req: &mut Req, by: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 14)
            .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
        let mut s = app.lock();
        if s.sync.telegram_consents.gone {
            return Err(crate::no_such_endpoint());
        }
        let now = s.now();
        let who = crate::devices::caller_of(&s.sync, req)?;
        let kind = s
            .sync
            .people
            .get(&who.person)
            .and_then(|p| p.device(by))
            .map(|d| d.kind);
        if kind != Some("device") {
            return Err(error(
                403,
                "telegram_consent_machine_only",
                "consent to going through Telegram is given at a terminal: run `gruntas telegram` on one of your machines",
                None,
            ));
        }
        let v: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| crate::errors::bad_request())?;
        let version = v
            .get("telegram_consent")
            .and_then(|c| c.get("version"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| invalid("telegram_consent", "must be an object with a version"))?;
        let known = if s.sync.telegram_consents.first_only {
            &VERSIONS[..1]
        } else {
            &VERSIONS[..]
        };
        if !known.contains(&version) {
            return Err(error(
                422,
                "telegram_consent_version",
                &format!(
                    "the consent text {:?} is not one this registry knows — update gruntas and run `gruntas telegram` again",
                    version.chars().take(64).collect::<String>()
                ),
                None,
            ));
        }
        let c = Consent {
            version: version.to_owned(),
            given_at: Some(now),
            device: by.to_owned(),
            withdrawn_at: None,
        };
        let answer = serialize(&c);
        s.sync.telegram_consents.by_person.insert(who.person, c);
        Ok(Resp::json(200, &Json::map([("telegram_consent", answer)])))
    };
    run().unwrap_or_else(|r| r)
}

/// `GET /_telegram_consent`: every person's record, withdrawals too.
/// Stand-in only.
pub fn seen(app: &App) -> Resp {
    let s = app.lock();
    let mut people: Vec<(&String, &Consent)> = s.sync.telegram_consents.by_person.iter().collect();
    people.sort_by(|a, b| a.0.cmp(b.0));
    let records = people
        .into_iter()
        .map(|(person, c)| {
            let Json::Obj(mut fields) = serialize(c) else {
                unreachable!("a consent serializes to an object")
            };
            fields.insert(0, ("person".into(), Json::str(person)));
            fields.push((
                "withdrawn_at".into(),
                c.withdrawn_at
                    .map_or(Json::Null, |t| Json::str(rfc3339_nano(t))),
            ));
            Json::Obj(fields)
        })
        .collect();
    Resp::json(200, &Json::map([("telegram_consents", Json::Arr(records))]))
}

/// `PUT /_telegram_consent/outage` with `{"gone": bool, "first_only":
/// bool}`. Stand-in only.
pub fn outage(app: &App, req: &mut Req) -> Resp {
    let Ok(body) = req.read_body(1 << 10) else {
        return crate::errors::bad_request();
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return crate::errors::bad_request();
    };
    let flag = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let mut s = app.lock();
    s.sync.telegram_consents.gone = flag("gone");
    s.sync.telegram_consents.first_only = flag("first_only");
    Resp::empty(204)
}
