//! The relay for a pairing's code (the onboarding spec, D6, R-ONB-14; the
//! registry's side is gruntas/cloud's OC01). The machine that opened a
//! pairing posts one record per other machine of the person's, each sealed
//! to that machine and signed by the opener, and the registry hands each
//! to its device in that device's presence refresh until the pairing's ten
//! minutes are up:
//!
//!   POST /v1/users/:user_id/pairing/codes   signed by the opening device:
//!        { "pairing": id, "pairing_codes": [{ "device", "sealed" }] }
//!
//! The pairing is a new machine's, or the invite pairing an admin's machine
//! opened for a teammate who asked to join (`inv_…`, R-ONB-34): that
//! machine relays the code to its person's other machines the same way.
//!
//! The registry reads no code: it keeps the device, the bytes and the
//! times, nothing else. A record for a device that is not another active
//! machine of the person's is refused — a courtesy, as a receiver trusts
//! none of this and checks the record itself. A later record for a device
//! replaces the earlier one.
//!
//! The stand-in's own reads: `GET /_pairing_codes` (every record held,
//! bytes as hex), and `POST /_pairing_codes/:device` (a record put in front
//! of a device as a hostile registry would: replayed, forged, redirected).

use crate::devices::{caller_of, key_device, signed_device};
use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, hex, rfc3339_nano};
use crate::sync::{SyncStore, blob, burst, caller};
use jiff::{SignedDuration, Timestamp};

const LIFETIME: SignedDuration = SignedDuration::from_mins(10);
/// The largest record a relay holds (`pairing_code::MAX_RECORD`, rounded up).
const SEALED_BYTES: usize = 4 * 1024;
/// The most machines one post names.
const RECIPIENTS: usize = 64;

#[derive(Clone, Debug)]
pub struct Relayed {
    pub pairing: String,
    pub sealed: Vec<u8>,
    pub expires_at: Timestamp,
}

fn sweep(s: &mut SyncStore, now: Timestamp) {
    s.pairing_codes.retain(|_, r| r.expires_at > now);
}

/// POST /v1/users/:user_id/pairing/codes.
pub fn relay(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 20)
            .map_err(|_| crate::errors::bad_request())?;
        let mut s = app.lock();
        let now = s.now();
        let who = caller_of(&s.sync, req)?;
        burst(&mut s.sync, &caller(req), "pairing_codes", now)?;
        key_device(&s.sync, &who)?;
        let by = signed_device(&mut s.sync, req, &who, &body)?;
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let f = v.fields();
        let pairing = match f.get_value("pairing") {
            Some(Value::Str(p)) if !p.is_empty() && p.len() <= 64 => p.clone(),
            _ => return Err(invalid("pairing", "must be the pairing's id")),
        };
        let Some(Value::Arr(items)) = f.get_value("pairing_codes") else {
            return Err(invalid("pairing_codes", "must be a list"));
        };
        if items.len() > RECIPIENTS {
            return Err(invalid("pairing_codes", "names too many devices"));
        }
        let person = s
            .sync
            .people
            .get(&who.person)
            .cloned()
            .ok_or_else(crate::devices::no_device_list)?;
        let mut held = Vec::new();
        for item in items {
            let f = item.fields();
            let device = match f.get_value("device") {
                Some(Value::Str(d)) => d.clone(),
                _ => return Err(invalid("device", "must be a device id")),
            };
            let sealed = match f.get_value("sealed") {
                Some(Value::Str(h)) => blob("sealed", h, None, Some(SEALED_BYTES))?,
                _ => return Err(invalid("sealed", "must be hex")),
            };
            match person.device(&device) {
                Some(d) if d.active() && d.kind == "device" && d.id != by => {
                    held.push((device, sealed))
                }
                _ => {
                    return Err(error(
                        404,
                        "no_device",
                        &format!("device {device} is not another active machine on your list"),
                        None,
                    ));
                }
            }
        }
        sweep(&mut s.sync, now);
        let n = held.len();
        for (device, sealed) in held {
            s.sync.pairing_codes.insert(
                device,
                Relayed {
                    pairing: pairing.clone(),
                    sealed,
                    expires_at: now + LIFETIME,
                },
            );
        }
        Ok(Resp::json(
            201,
            &Json::map([("relayed", Json::Int(n as i64))]),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// What a presence refresh carries for `device`: its record, if one is held.
pub fn waiting(s: &SyncStore, device: &str, now: Timestamp) -> Json {
    let items = s
        .pairing_codes
        .get(device)
        .filter(|r| r.expires_at > now)
        .map(|r| Json::map([("sealed", Json::str(hex(&r.sealed)))]))
        .into_iter()
        .collect();
    Json::Arr(items)
}

/// GET /_pairing_codes: every record held, by device.
pub fn seen(app: &App) -> Resp {
    let s = app.lock();
    let mut held: Vec<(&String, &Relayed)> = s.sync.pairing_codes.iter().collect();
    held.sort_by_key(|(d, _)| (*d).clone());
    let held = held
        .into_iter()
        .map(|(d, r)| {
            Json::map([
                ("device", Json::str(d)),
                ("pairing", Json::str(&r.pairing)),
                ("sealed", Json::str(hex(&r.sealed))),
                ("expires_at", Json::str(rfc3339_nano(r.expires_at))),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("pairing_codes", Json::Arr(held))]))
}

/// POST /_pairing_codes/:device with `{ "sealed": hex }`: the record put in
/// front of `device` as a hostile registry would, with no checks at all.
pub fn plant(app: &App, req: &mut Req, device: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 20)
            .map_err(|_| crate::errors::bad_request())?;
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let sealed = match v.fields().get_value("sealed") {
            Some(Value::Str(h)) => blob("sealed", h, None, Some(SEALED_BYTES))?,
            _ => return Err(invalid("sealed", "must be hex")),
        };
        let mut s = app.lock();
        let now = s.now();
        s.sync.pairing_codes.insert(
            device.to_string(),
            Relayed {
                pairing: "planted".into(),
                sealed,
                expires_at: now + LIFETIME,
            },
        );
        Ok(Resp::empty(204))
    };
    run().unwrap_or_else(|r| r)
}
