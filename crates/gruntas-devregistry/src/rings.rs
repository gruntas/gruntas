//! Rings (the Telegram spec, D7, D15), standing in for the registry's ring
//! endpoint (gruntas/cloud, RT04): a machine asks, on its API key alone, for
//! one content-free ring, and the stand-in keeps it once per digest. It
//! applies none of D8 (quiet hours, the budget, the classes switched off)
//! and asks no ring relay. The wire contract is `gruntas_api::sync`'s
//! `ring`; `GET /_rings` (stand-in only) shows what was kept.
//!
//! The person's ring preferences (D8) stand in for the registry's route
//! too: `PUT /v1/users/:user_id/ring_preferences` with `{"preferences": …}`
//! (`ring::Preferences`), signed by one of the person's devices, kept as
//! sent once they check; `GET` the same path answers them, or D8's
//! defaults before any write.

use crate::devices::{caller_of, key_device};
use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, rfc3339_nano};
use crate::sync::{burst, caller};
use gruntas_client::ring::{self, Class};
use jiff::Timestamp;

/// One ring as the stand-in keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub person: String,
    pub device: String,
    pub class: String,
    pub count: u64,
    pub machine: String,
    pub fingerprint: String,
    pub nonce: String,
    pub digest: String,
    pub at: Timestamp,
}

const FIELDS: [&str; 6] = [
    "class",
    "count",
    "machine",
    "fingerprint",
    "nonce",
    "digest",
];

fn hex_of(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// POST /v1/users/:user_id/rings: one ring, kept once per digest. Anything
/// beside the six fields is refused, so no text rides along.
pub fn create(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 14)
            .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
        let mut s = app.lock();
        let now = s.now();
        let who = caller_of(&s.sync, req)?;
        let device = key_device(&s.sync, &who)?;
        burst(&mut s.sync, &caller(req), "rings", now)?;
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let Some(Value::Obj(given)) = v.get("ring").map(|m| &m.value) else {
            return Err(invalid("ring", "must be an object"));
        };
        if let Some(m) = given.iter().find(|m| !FIELDS.contains(&m.key.as_str())) {
            return Err(invalid(
                "ring",
                &format!("{} is not a field it takes", m.key.escape_debug()),
            ));
        }
        let str_of = |k: &str| match given.iter().find(|m| m.key == k).map(|m| &m.value) {
            Some(Value::Str(x)) => Some(x.clone()),
            _ => None,
        };
        let class = str_of("class")
            .filter(|c| Class::ALL.iter().any(|k| k.as_str() == c))
            .ok_or_else(|| invalid("class", "must be one of the ring classes"))?;
        let count = match given.iter().find(|m| m.key == "count").map(|m| &m.value) {
            Some(Value::Num(n)) => n.parse::<u64>().ok().filter(|n| (1..=10_000).contains(n)),
            _ => None,
        }
        .ok_or_else(|| invalid("count", "must be a whole number from 1"))?;
        let machine = str_of("machine")
            .filter(|m| {
                !m.is_empty()
                    && m.len() <= ring::MAX_MACHINE_NAME
                    && m.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
            })
            .ok_or_else(|| {
                invalid(
                    "machine",
                    "must be 1 to 32 letters, digits, '.', '_' or '-'",
                )
            })?;
        let fingerprint = str_of("fingerprint")
            .filter(|f| hex_of(f, 32))
            .ok_or_else(|| invalid("fingerprint", "must be 32 lower-case hex digits"))?;
        let nonce = str_of("nonce")
            .filter(|n| hex_of(n, 32))
            .ok_or_else(|| invalid("nonce", "must be 32 lower-case hex digits"))?;
        let digest = str_of("digest")
            .filter(|d| hex_of(d, 64))
            .ok_or_else(|| invalid("digest", "must be 64 lower-case hex digits"))?;
        let repeated = s
            .sync
            .rings
            .iter()
            .any(|r| r.person == who.person && r.digest == digest);
        if !repeated {
            s.sync.rings.push(Ring {
                person: who.person.clone(),
                device,
                class,
                count,
                machine,
                fingerprint,
                nonce,
                digest,
                at: now,
            });
        }
        Ok(Resp::json(
            200,
            &Json::map([(
                "ring",
                Json::map([("deduplicated", Json::Raw(repeated.to_string()))]),
            )]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// `GET /_rings`: every ring kept, in order. Stand-in only.
pub fn seen(app: &App) -> Resp {
    let s = app.lock();
    let rings = s
        .sync
        .rings
        .iter()
        .map(|r| {
            Json::map([
                ("device", Json::str(&r.device)),
                ("class", Json::str(&r.class)),
                ("count", Json::Int(r.count as i64)),
                ("machine", Json::str(&r.machine)),
                ("fingerprint", Json::str(&r.fingerprint)),
                ("nonce", Json::str(&r.nonce)),
                ("digest", Json::str(&r.digest)),
                ("at", Json::str(rfc3339_nano(r.at))),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("rings", Json::Arr(rings))]))
}

/// PUT /v1/users/:user_id/ring_preferences: the person's preferences,
/// checked and kept, answered as kept.
pub fn put_preferences(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 14)
            .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
        let prefs = ring::Preferences::from_body(&body).map_err(|e| invalid("preferences", &e))?;
        let json = prefs.to_json();
        let mut s = app.lock();
        let who = caller_of(&s.sync, req)?;
        s.sync.ring_preferences.insert(who.person, json.clone());
        Ok(Resp::json(
            200,
            &Json::map([("preferences", Json::Raw(json))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/users/:user_id/ring_preferences: as last written, else D8's
/// defaults in UTC.
pub fn show_preferences(app: &App, req: &Req) -> Resp {
    let s = app.lock();
    let who = match caller_of(&s.sync, req) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let json = s
        .sync
        .ring_preferences
        .get(&who.person)
        .cloned()
        .unwrap_or_else(|| ring::Preferences::defaults("UTC").to_json());
    Resp::json(200, &Json::map([("preferences", Json::Raw(json))]))
}
