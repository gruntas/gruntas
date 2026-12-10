//! A person's sealed records (the assistant's spec, D3), standing in for
//! the registry's (gruntas/cloud `registry/`, `Api::V1::Users::
//! RecordsController` and `PersonRecord`, ticket AS02): kind `assistant`,
//! `notebook`, `approvalKeys` (the Telegram spec's D10), `assistantV2`
//! (its D14: the attributed assistant record), which the registry takes
//! too, or `id_key` (the central state store's id key, its spec's D6), one
//! row per person and kind, latest only, bytes it never
//! opens. A write names the revision it replaces and is stored only if
//! that is the stored one; a read names the revision the device has and
//! gets nothing when the stored one is not above it. Both calls are signed
//! by a device of the person that is not revoked or removed. The client's
//! side is `gruntas_client::assistant::wire`.

use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, hex, rfc3339_nano};
use crate::sync::{blob, burst, caller};
use jiff::Timestamp;

/// The kinds there are.
const KINDS: [&str; 5] = [
    "assistant",
    "notebook",
    "approvalKeys",
    "assistantV2",
    "id_key",
];
/// The most sealed bytes a record takes (`PersonRecord::SEALED_BYTES`).
const SEALED_BYTES: usize = gruntas_client::assistant::MAX_SEALED;
/// The highest revision: whole numbers a JSON client reads back exactly.
const MOST_REVISION: u64 = (1 << 53) - 1;

/// A record as the registry keeps it: the bytes, opaque, the revision the
/// writer gave, the device that wrote it and when.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonRecord {
    pub sealed: Vec<u8>,
    pub revision: u64,
    pub device: String,
    pub updated_at: Timestamp,
}

fn person(req: &Req) -> String {
    crate::store::person_for(&crate::auth::token(req).unwrap_or_default())
}

fn kind_of(kind: &str) -> Result<(), Resp> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(error(
            404,
            "unknown_record_kind",
            "records are of kind assistant, notebook, approvalKeys, assistantV2 or id_key",
            None,
        ))
    }
}

/// Room for the hex of a full record and its JSON around it
/// (`RecordsController::BODY_BYTES`).
const BODY_BYTES: u64 = 1 << 20;

/// Whether the body is over `BODY_BYTES`, refused as the registry does,
/// before the signature is checked.
pub fn oversized(req: &Req) -> bool {
    req.header("Content-Length")
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|n| n > BODY_BYTES)
}

pub fn too_large() -> Resp {
    error(
        413,
        "record_too_large",
        &format!("a record is at most {SEALED_BYTES} bytes sealed"),
        None,
    )
}

/// A JSON whole number from `least` to `MOST_REVISION`.
fn number(given: &[crate::json::Member], field: &str, least: u64) -> Result<u64, Resp> {
    let n = match given.iter().find(|m| m.key == field).map(|m| &m.value) {
        Some(Value::Num(n)) => n
            .parse::<u64>()
            .ok()
            .filter(|n| (least..=MOST_REVISION).contains(n)),
        _ => None,
    };
    n.ok_or_else(|| {
        invalid(
            field,
            &format!("must be a whole number from {least} to {MOST_REVISION}"),
        )
    })
}

/// PUT /v1/users/:user_id/records/:kind, signed by `device`: `record:
/// {sealed, revision, replaces}`, stored only if the stored revision is
/// `replaces` (0: no row), else `409 record_conflict` with the stored one
/// in `details.revision`.
pub fn put(app: &App, req: &mut Req, kind: &str, device: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(4 << 20)
            .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
        kind_of(kind)?;
        let mut s = app.lock();
        let now = s.now();
        burst(&mut s.sync, &caller(req), "person_records", now)?;
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let given: &[crate::json::Member] = match v.get("record").map(|m| &m.value) {
            Some(Value::Obj(m)) => m,
            _ => &[],
        };
        let sealed = match given.iter().find(|m| m.key == "sealed").map(|m| &m.value) {
            Some(Value::Str(h)) if h.len() > 2 * SEALED_BYTES => return Err(too_large()),
            Some(Value::Str(h)) => blob("sealed", h, None, None)?,
            _ => return Err(invalid("sealed", "must be hex")),
        };
        if sealed.is_empty() {
            return Err(invalid("sealed", "must not be empty"));
        }
        let replaces = number(given, "replaces", 0)?;
        let revision = number(given, "revision", 1)?;
        if revision <= replaces {
            return Err(invalid(
                "revision",
                "must be above the revision it replaces",
            ));
        }
        let key = (person(req), kind.to_owned());
        let stored = s.sync.person_records.get(&key).map_or(0, |r| r.revision);
        if stored != replaces {
            let details = Json::map([("revision", Json::Int(stored as i64))]);
            return Err(error(
                409,
                "record_conflict",
                &format!("the record is at revision {stored}, not the one this write replaces"),
                Some(details),
            ));
        }
        s.sync.person_records.insert(
            key,
            PersonRecord {
                sealed,
                revision,
                device: device.to_owned(),
                updated_at: now,
            },
        );
        let record = Json::map([
            ("kind", Json::str(kind)),
            ("revision", Json::Int(revision as i64)),
            ("device", Json::str(device)),
            ("updated_at", Json::str(rfc3339_nano(now))),
        ]);
        Ok(Resp::json(200, &Json::map([("record", record)])))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/users/:user_id/records/:kind[?known=N], signed: the record, or
/// `204` when its revision is not above `known`, or `404 no_record`.
pub fn show(app: &App, req: &Req, kind: &str) -> Resp {
    let run = || -> Result<Resp, Resp> {
        kind_of(kind)?;
        // A bare `known`, as Rack reads it, is none.
        let known = match req.query.split('&').any(|p| p.starts_with("known=")) {
            false => None,
            true => Some(
                req.query_get("known")
                    .parse::<u64>()
                    .ok()
                    .filter(|n| *n <= MOST_REVISION)
                    .ok_or_else(|| {
                        invalid(
                            "known",
                            &format!("must be a whole number from 0 to {MOST_REVISION}"),
                        )
                    })?,
            ),
        };
        let s = app.lock();
        let row = s
            .sync
            .person_records
            .get(&(person(req), kind.to_owned()))
            .ok_or_else(|| {
                error(
                    404,
                    "no_record",
                    &format!("no {kind} record has been written"),
                    None,
                )
            })?;
        if known.is_some_and(|k| row.revision <= k) {
            return Ok(Resp::empty(204));
        }
        let record = Json::map([
            ("kind", Json::str(kind)),
            ("revision", Json::Int(row.revision as i64)),
            ("device", Json::str(&row.device)),
            ("sealed", Json::str(hex(&row.sealed))),
            ("updated_at", Json::str(rfc3339_nano(row.updated_at))),
        ]);
        Ok(Resp::json(200, &Json::map([("record", record)])))
    };
    run().unwrap_or_else(|r| r)
}
