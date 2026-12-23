//! The central state store (central state spec, D1, D9, D20; R-CST-1,
//! R-CST-2, R-CST-5), standing in for the registry's (gruntas/cloud
//! `registry/`): a person's sealed records — session, list, answer,
//! retraction, head, change-log segment, machine_added, project, ledger and backlog — keyed by HMAC id, their bytes
//! never opened. Beside the bytes it keeps D9's envelope and nothing else:
//! the id, the kind, the device that signed the write, the version, its own
//! sequence and time, and a push hint. A write names the version it
//! replaces and is stored only if that is the stored one (`409
//! record_conflict`); an answer, a retraction or a machine_added is written
//! once (`409 record_written`), and a machine_added is never removed. A removal leaves a tombstone, which the feed carries.
//!
//! One feed: `since=0` returns every live record, a cursor the records
//! changed and removed after it and the next cursor, held up to 25 seconds
//! while there are none and woken by a write. It also carries the host
//! commands sent the device that asks, unanswered, in the same sequence
//! (`commands.rs`), so a daemon holding it is delivered one at once (D20,
//! R-CST-18). Every call is signed by a
//! device of the person that is not revoked or removed (`sync::signed`).
//! The wire contract is `gruntas_api::state`.

use crate::encode::Json;
use crate::errors::{error, invalid};
use crate::http::{Req, Resp};
use crate::json::{Member, Value};
use crate::store::{App, hex, rfc3339_nano};
use crate::sync::{blob, burst, caller};
use jiff::Timestamp;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The kinds there are (R-CST-1, R-ONB-32), those written once (D11), and
/// those written once and never removed: a machine's announcement, held
/// under an id the client derives from the added device, which the
/// registry cannot check (gruntas/cloud's `state_record.rb`).
const KINDS: [&str; 10] = [
    "session",
    "list",
    "answer",
    "retraction",
    "head",
    "changes",
    "machine_added",
    "project",
    "ledger",
    "backlog",
];
const WRITE_ONCE: [&str; 3] = ["answer", "retraction", "machine_added"];
const KEPT: [&str; 1] = ["machine_added"];
/// What a browser (the inbox) may not write.
const NOT_FROM_A_BROWSER: [&str; 1] = ["machine_added"];
/// The push hints (D9, D10).
const HINTS: [&str; 3] = ["none", "needs_you", "finished"];
/// The most sealed bytes a record takes (R-CST-4), as
/// `gruntas_api::state::MAX_SEALED` (a dev-dependency here, so not named).
const SEALED_BYTES: usize = 256 * 1024;
/// An id is an HMAC-SHA256, hex (`gruntas_api::state::ID_BYTES`).
const ID_BYTES: usize = 32;
/// The highest version: whole numbers a JSON client reads back exactly.
const MOST_VERSION: u64 = (1 << 53) - 1;
/// The longest an empty poll is held (R-CST-5).
pub const LONGEST_WAIT: Duration = Duration::from_secs(25);
/// What one page of the feed takes, past its first record, counted as it
/// is sent: hex and room for an envelope a record (`PAGE_COST`). Under the
/// client's 1 MiB answer (`gruntas_api::state::PAGE_BYTES`).
const PAGE_BYTES: usize = 768 * 1024;
const PAGE_COST: usize = 512;

/// A person's store: their records by id, the feed's sequence, the last
/// one given, and the pushes the stand-in would have sent.
#[derive(Clone, Debug, Default)]
pub struct Store {
    pub seq: u64,
    pub records: HashMap<String, Record>,
    pub pushes: Vec<Push>,
    /// How it misbehaves, when a test asks it to (`hostile`).
    pub hostile: Hostile,
}

/// A push for a record whose hint asks for one (D10, R-CST-20): fixed text
/// and a link to the item, the record's id, nothing from the record. The
/// stand-in keeps them for a test to read (`GET /_pushes`); the registry
/// sends them. `gruntas_api::state::push` is the contract.
#[derive(Clone, Debug, PartialEq)]
pub struct Push {
    pub text: &'static str,
    pub link: String,
}

/// Where a push's link opens the item: the inbox, which the Mini App
/// opens too.
const PUSH_INBOX: &str = "https://keys.gruntas.com/inbox?item=";

/// The push a write sends: one when its hint asks for one that the version
/// it replaced did not, so a list rewritten while its decision waits
/// pushes once.
fn push_for(hint: &str, before: Option<&str>, id: &str) -> Option<Push> {
    let text = match hint {
        "needs_you" => "A decision needs you",
        "finished" => "An agent finished",
        _ => return None,
    };
    (before != Some(hint)).then(|| Push {
        text,
        link: format!("{PUSH_INBOX}{id}"),
    })
}

/// The stand-in misbehaving on purpose, as the server side is assumed to
/// (central state D1, D23; the CS10 tests): it keeps every write once
/// asked to, so it can serve an older one again (a rollback, and with a
/// write over it a fork) or copy one under another id (a replay); and it
/// holds a device's records of a kind back from every feed until
/// released (withheld, then late). A registry never does any of it on
/// purpose; a client must survive one that does. The writes it keeps are
/// test material, not what the store holds: `seen` (R-CST-2) shows the
/// records as served.
#[derive(Clone, Debug, Default)]
pub struct Hostile {
    /// Every write each id took since `record`, oldest first.
    pub history: Option<HashMap<String, Vec<Record>>>,
    /// (device, kind) whose live records no feed carries.
    pub withheld: Vec<(String, String)>,
}

impl Hostile {
    fn hides(&self, r: &Record) -> bool {
        !r.removed
            && self
                .withheld
                .iter()
                .any(|(d, k)| d.eq_ignore_ascii_case(&r.device) && *k == r.kind)
    }
}

impl Store {
    /// The feed's last sequence: 1 for an empty store, so the cursor a
    /// snapshot gives is never 0 and the next poll is held, not another
    /// snapshot. The first record is at 2.
    fn head(&self) -> u64 {
        self.seq.max(1)
    }

    /// The sequence the next write, removal or host command takes.
    pub(crate) fn advance(&mut self) -> u64 {
        self.seq = self.head() + 1;
        self.seq
    }
}

/// A record as the registry keeps it: D9's envelope and the bytes, opaque.
/// A tombstone keeps its envelope, the version after the one it removed,
/// and no bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub kind: String,
    pub version: u64,
    pub device: String,
    pub seq: u64,
    pub updated_at: Timestamp,
    pub hint: String,
    pub sealed: Vec<u8>,
    pub removed: bool,
}

fn person(req: &Req) -> String {
    crate::store::person_for(&crate::auth::token(req).unwrap_or_default())
}

fn id_of(id: &str) -> Result<String, Resp> {
    let id = id.to_ascii_lowercase();
    if id.len() == 2 * ID_BYTES && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(invalid(
            "id",
            &format!("must be {} hex characters", 2 * ID_BYTES),
        ))
    }
}

fn text<'a>(given: &'a [Member], field: &str) -> Option<&'a str> {
    match given.iter().find(|m| m.key == field).map(|m| &m.value) {
        Some(Value::Str(s)) => Some(s),
        _ => None,
    }
}

/// A JSON whole number from `least` to `MOST_VERSION`.
fn number(given: &[Member], field: &str, least: u64) -> Result<u64, Resp> {
    let n = match given.iter().find(|m| m.key == field).map(|m| &m.value) {
        Some(Value::Num(n)) => n
            .parse::<u64>()
            .ok()
            .filter(|n| (least..=MOST_VERSION).contains(n)),
        _ => None,
    };
    n.ok_or_else(|| {
        invalid(
            field,
            &format!("must be a whole number from {least} to {MOST_VERSION}"),
        )
    })
}

/// The `record` object of a body.
fn record_of(req: &mut Req) -> Result<Vec<Member>, Resp> {
    let body = req
        .read_body(4 << 20)
        .map_err(|_| error(400, "bad_request", "the body could not be read", None))?;
    let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
    match v.get("record").map(|m| &m.value) {
        Some(Value::Obj(m)) => Ok(m.clone()),
        _ => Ok(Vec::new()),
    }
}

fn conflict(stored: u64) -> Resp {
    let details = Json::map([("version", Json::Int(stored as i64))]);
    error(
        409,
        "record_conflict",
        &format!("the record is at version {stored}, not the one this write replaces"),
        Some(details),
    )
}

/// The envelope, as the feed and a write's answer show it; the bytes too
/// when `sealed`.
fn envelope(id: &str, r: &Record, sealed: bool) -> Json {
    let mut pairs = vec![
        ("id".to_owned(), Json::str(id)),
        ("kind".to_owned(), Json::str(&r.kind)),
        ("version".to_owned(), Json::Int(r.version as i64)),
        ("device".to_owned(), Json::str(&r.device)),
        ("seq".to_owned(), Json::Int(r.seq as i64)),
        (
            "updated_at".to_owned(),
            Json::str(rfc3339_nano(r.updated_at)),
        ),
        ("hint".to_owned(), Json::str(&r.hint)),
    ];
    if sealed {
        pairs.push(("sealed".to_owned(), Json::str(hex(&r.sealed))));
    }
    Json::map_of(pairs)
}

/// PUT /v1/users/:user_id/state/records/:id, signed by `device`: `record:
/// {kind, version, replaces, hint, sealed}`, stored only if the stored
/// version is `replaces` (0: none), else `409 record_conflict` with the
/// stored one in `details.version`. An id keeps its kind (`409
/// kind_mismatch`); an answer or retraction id is written once, tombstone
/// or not (`409 record_written`).
pub fn put(app: &App, req: &mut Req, id: &str, device: &str) -> Resp {
    put_in(app, req, id, device, None)
}

/// `put`, into the store `at` names (a shared project's, `projects.rs`)
/// rather than the caller's person's.
pub fn put_in(app: &App, req: &mut Req, id: &str, device: &str, at: Option<&str>) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let id = id_of(id)?;
        let given = record_of(req)?;
        let kind = text(&given, "kind")
            .filter(|k| KINDS.contains(k))
            .ok_or_else(|| invalid("kind", &format!("must be one of {}", KINDS.join(", "))))?
            .to_owned();
        let hint = text(&given, "hint").unwrap_or("none");
        if !HINTS.contains(&hint) {
            return Err(invalid(
                "hint",
                &format!("must be one of {}", HINTS.join(", ")),
            ));
        }
        let sealed = match text(&given, "sealed") {
            Some(h) if h.len() > 2 * SEALED_BYTES => {
                return Err(error(
                    413,
                    "record_too_large",
                    &format!("a record is at most {SEALED_BYTES} bytes sealed"),
                    None,
                ));
            }
            Some(h) => blob("sealed", h, None, None)?,
            None => return Err(invalid("sealed", "must be hex")),
        };
        if sealed.is_empty() {
            return Err(invalid("sealed", "must not be empty"));
        }
        let replaces = number(&given, "replaces", 0)?;
        let version = number(&given, "version", 1)?;
        if version <= replaces {
            return Err(invalid("version", "must be above the version it replaces"));
        }
        let mut s = app.lock();
        if NOT_FROM_A_BROWSER.contains(&kind.as_str())
            && s.sync
                .people
                .get(&person(req))
                .and_then(|p| p.device(device))
                .is_some_and(|d| d.kind == "browser")
        {
            return Err(error(
                403,
                "record_read_only",
                &format!("a {kind} record is not written from here"),
                None,
            ));
        }
        let now = s.now();
        burst(&mut s.sync, &caller(req), "state_records", now)?;
        let recorded = s.sync.state_recorded;
        let store = s
            .sync
            .state
            .entry(at.map_or_else(|| person(req), str::to_owned))
            .or_default();
        if recorded && store.hostile.history.is_none() {
            store.hostile.history = Some(HashMap::new());
        }
        if let Some(stored) = store.records.get(&id) {
            if stored.kind != kind {
                return Err(error(
                    409,
                    "kind_mismatch",
                    &format!("this id holds a {} record", stored.kind),
                    None,
                ));
            }
            if WRITE_ONCE.contains(&kind.as_str()) {
                return Err(error(
                    409,
                    "record_written",
                    &format!("an {kind} is written once"),
                    None,
                ));
            }
        }
        let stored = store.records.get(&id).map_or(0, |r| r.version);
        if stored != replaces {
            return Err(conflict(stored));
        }
        let seq = store.advance();
        if let Some(p) = push_for(
            hint,
            store
                .records
                .get(&id)
                .filter(|r| !r.removed)
                .map(|r| r.hint.as_str()),
            &id,
        ) {
            store.pushes.push(p);
        }
        let record = Record {
            kind,
            version,
            device: device.to_owned(),
            seq,
            updated_at: now,
            hint: hint.to_owned(),
            sealed,
            removed: false,
        };
        let answer = envelope(&id, &record, false);
        if let Some(h) = &mut store.hostile.history {
            h.entry(id.clone()).or_default().push(record.clone());
        }
        store.records.insert(id, record);
        drop(s);
        app.woken.notify_all();
        Ok(Resp::json(200, &Json::map([("record", answer)])))
    };
    run().unwrap_or_else(|r| r)
}

/// DELETE /v1/users/:user_id/state/records/:id, signed by `device`:
/// `record: {version}`, the live version it removes, else `409
/// record_conflict`. Leaves a tombstone one version above it, which the
/// feed carries, so a write still naming the removed version conflicts
/// rather than undoing the removal; `404 no_record` for none, or one
/// already removed.
pub fn remove(app: &App, req: &mut Req, id: &str, device: &str) -> Resp {
    remove_in(app, req, id, device, None)
}

/// `remove`, from the store `at` names.
pub fn remove_in(app: &App, req: &mut Req, id: &str, device: &str, at: Option<&str>) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let id = id_of(id)?;
        let given = record_of(req)?;
        let version = number(&given, "version", 1)?;
        let mut s = app.lock();
        let now = s.now();
        burst(&mut s.sync, &caller(req), "state_records", now)?;
        let store = s
            .sync
            .state
            .entry(at.map_or_else(|| person(req), str::to_owned))
            .or_default();
        let r = store
            .records
            .get(&id)
            .filter(|r| !r.removed)
            .cloned()
            .ok_or_else(|| error(404, "no_record", "there is no such record", None))?;
        if KEPT.contains(&r.kind.as_str()) {
            return Err(error(
                409,
                "record_written",
                &format!("a {} is never removed", r.kind),
                None,
            ));
        }
        if r.version != version {
            return Err(conflict(r.version));
        }
        if version == MOST_VERSION {
            return Err(invalid(
                "version",
                "is the highest there is; the record cannot be removed",
            ));
        }
        let tombstone = Record {
            version: version + 1,
            device: device.to_owned(),
            seq: store.advance(),
            updated_at: now,
            hint: "none".to_owned(),
            sealed: Vec::new(),
            removed: true,
            ..r
        };
        let answer = envelope(&id, &tombstone, false);
        store.records.insert(id, tombstone);
        drop(s);
        app.woken.notify_all();
        Ok(Resp::json(200, &Json::map([("record", answer)])))
    };
    run().unwrap_or_else(|r| r)
}

/// How long a poll is held: `wait` seconds, at most `LONGEST_WAIT`, and
/// that when not given.
fn wait_of(req: &Req) -> Result<Duration, Resp> {
    if !req.query.split('&').any(|p| p.starts_with("wait=")) {
        return Ok(LONGEST_WAIT);
    }
    let n = req
        .query_get("wait")
        .parse::<u64>()
        .map_err(|_| invalid("wait", "must be a whole number of seconds"))?;
    Ok(Duration::from_secs(n).min(LONGEST_WAIT))
}

/// GET /v1/users/:user_id/state/feed?since=N[&wait=S], signed by `device`:
/// with `since` 0 (or none) every live record; with a cursor the records
/// changed after it in `records` and those removed in `removed`, in
/// sequence order. `commands` carries the host commands sent `device` after
/// the cursor (from 0, every one waiting), unanswered and live, in the same
/// sequence: the daemon's pickup over its long-poll (D20, R-CST-18). `next`
/// is the cursor to ask with next; `more` says a page was cut at its size
/// and the rest is there at once. With nothing after the cursor the call is
/// held until a write or a command or `wait` seconds pass (25 at most, and
/// by default), then answers empty with the same cursor. An empty store's
/// snapshot gives cursor 1, so its next poll is held too. A cursor past the
/// feed's last sequence is `422`: start again from 0. A held poll whose
/// device is revoked or removed meanwhile is refused when it wakes
/// (revocation and removal wake it).
pub fn feed(app: &App, req: &Req, device: &str) -> Resp {
    feed_in(app, req, device, None)
}

/// `feed`, of the store `at` names, which carries no host commands.
pub fn feed_in(app: &App, req: &Req, device: &str, at: Option<&str>) -> Resp {
    let run = || -> Result<Resp, Resp> {
        let since = match req.query_get("since") {
            s if s.is_empty() => 0,
            s => s
                .parse::<u64>()
                .ok()
                .filter(|n| *n <= MOST_VERSION)
                .ok_or_else(|| invalid("since", "must be a whole number"))?,
        };
        let deadline = Instant::now() + wait_of(req)?;
        let who = person(req);
        let mut s = app.lock();
        loop {
            match s.sync.people.get(&who).and_then(|p| p.device(device)) {
                Some(d) => crate::devices::refuse_if_revoked(d)?,
                None => {
                    return Err(error(
                        403,
                        "device_revoked",
                        "the device this call is signed by is not on your device list",
                        None,
                    ));
                }
            }
            let now = s.now();
            let empty = Store::default();
            let key = at.map_or_else(|| who.clone(), str::to_owned);
            let store = s.sync.state.get(&key).unwrap_or(&empty);
            if since > store.head() {
                return Err(invalid(
                    "since",
                    &format!(
                        "is past this feed's last sequence ({}); start again from 0",
                        store.head()
                    ),
                ));
            }
            // Records and commands, one sequence: (seq, bytes, the JSON).
            let records = store
                .records
                .iter()
                .filter(|(_, r)| {
                    r.seq > since && !(since == 0 && r.removed) && !store.hostile.hides(r)
                })
                .map(|(id, r)| (r.seq, r.sealed.len(), Item::Record(id, r)));
            let commands = crate::commands::after(&s.sync, device, since, now)
                .filter(|_| at.is_none())
                .map(|(id, c)| (c.seq, c.sealed.len(), Item::Command(id, c)));
            let mut after: Vec<(u64, usize, Item)> = records.chain(commands).collect();
            let left = deadline.saturating_duration_since(Instant::now());
            if after.is_empty() && since > 0 && !left.is_zero() {
                s = app
                    .woken
                    .wait_timeout(s, left)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                continue;
            }
            after.sort_by_key(|(seq, _, _)| *seq);
            // Not cut: the store's last sequence, past any tombstone a
            // snapshot leaves out. Cut: the last one given.
            let (mut records, mut removed, mut commands, mut bytes, mut next, mut more) =
                (Vec::new(), Vec::new(), Vec::new(), 0, store.head(), false);
            for (i, (_, len, item)) in after.iter().enumerate() {
                let cost = 2 * len + PAGE_COST;
                if i > 0 && bytes + cost > PAGE_BYTES {
                    (next, more) = (after[i - 1].0, true);
                    break;
                }
                bytes += cost;
                match item {
                    Item::Record(id, r) if r.removed => removed.push(envelope(id, r, false)),
                    Item::Record(id, r) => records.push(envelope(id, r, true)),
                    Item::Command(id, c) => commands.push(crate::commands::delivered(id, c)),
                }
            }
            let page = [
                ("records", Json::Arr(records)),
                ("removed", Json::Arr(removed)),
                ("commands", Json::Arr(commands)),
                ("next", Json::Int(next as i64)),
                ("more", Json::Raw(more.to_string())),
            ];
            return Ok(Resp::json(200, &Json::map(page)));
        }
    };
    run().unwrap_or_else(|r| r)
}

/// What one feed page carries: a record (or its tombstone), or a host
/// command for the device that asks.
enum Item<'a> {
    Record(&'a String, &'a Record),
    Command(&'a String, &'a crate::sync::HostCommand),
}

/// `GET /_state_store`: every record the stand-in holds, every field it
/// keeps, for a test to see that nothing beyond D9's envelope and the
/// bytes is stored (R-CST-2). Stand-in only.
pub fn seen(app: &App) -> Resp {
    let s = app.lock();
    let mut rows: Vec<(&String, &String, &Record)> = s
        .sync
        .state
        .iter()
        .flat_map(|(p, st)| st.records.iter().map(move |(id, r)| (p, id, r)))
        .collect();
    rows.sort_by_key(|(p, _, r)| ((*p).clone(), r.seq));
    let rows = rows
        .into_iter()
        .map(|(_, id, r)| {
            // Every field, by name: one added to `Record` must be shown here.
            let Record {
                kind,
                version,
                device,
                seq,
                updated_at,
                hint,
                sealed,
                removed,
            } = r;
            Json::map([
                ("id", Json::str(id)),
                ("kind", Json::str(kind)),
                ("version", Json::Int(*version as i64)),
                ("device", Json::str(device)),
                ("seq", Json::Int(*seq as i64)),
                ("updated_at", Json::str(rfc3339_nano(*updated_at))),
                ("hint", Json::str(hint)),
                ("sealed", Json::str(hex(sealed))),
                ("removed", Json::Raw(removed.to_string())),
            ])
        })
        .collect();
    Resp::json(200, &Json::map([("records", Json::Arr(rows))]))
}

/// `GET /_pushes`: every push the stand-in would have sent, in order,
/// each its text and its link (R-CST-20). Stand-in only.
pub fn pushes_seen(app: &App) -> Resp {
    let s = app.lock();
    let mut people: Vec<_> = s.sync.state.iter().collect();
    people.sort_by_key(|(p, _)| (*p).clone());
    let rows = people
        .into_iter()
        .flat_map(|(_, st)| st.pushes.iter())
        .map(|p| Json::map([("text", Json::str(p.text)), ("link", Json::str(&p.link))]))
        .collect();
    Resp::json(200, &Json::map([("pushes", Json::Arr(rows))]))
}

/// `POST /_state_store/hostile?act=…`: makes every person's store
/// misbehave (`Hostile`), for a test. Stand-in only.
///
/// - `record`: every store keeps every write from now on, one made later
///   too.
/// - `serve&id=I&index=N[&as=J]`: the `N`th write `I` took since `record`
///   made live again under `I` (or `J`, a replay under another id), at a
///   new sequence, so a feed from a cursor carries it; `404` when no store
///   kept such a write.
/// - `withhold&device=D&kind=K`: no feed carries `D`'s live `K` records.
/// - `release`: every record withheld is carried again, at a new sequence.
pub fn hostile(app: &App, req: &Req) -> Resp {
    let act = req.query_get("act");
    if !["record", "serve", "withhold", "release"].contains(&act.as_str()) {
        return invalid("act", "must be record, serve, withhold or release");
    }
    let mut s = app.lock();
    if act == "record" {
        s.sync.state_recorded = true;
    }
    let mut served = false;
    for store in s.sync.state.values_mut() {
        match act.as_str() {
            "record" => store.hostile.history = Some(HashMap::new()),
            "serve" => {
                let (id, index) = (
                    req.query_get("id").to_ascii_lowercase(),
                    req.query_get("index")
                        .parse::<usize>()
                        .unwrap_or(usize::MAX),
                );
                let Some(mut r) = store
                    .hostile
                    .history
                    .as_ref()
                    .and_then(|h| h.get(&id))
                    .and_then(|w| w.get(index))
                    .cloned()
                else {
                    continue;
                };
                let to = match req.query_get("as") {
                    a if a.is_empty() => id,
                    a => a.to_ascii_lowercase(),
                };
                r.seq = store.advance();
                store.records.insert(to, r);
                served = true;
            }
            "withhold" => store
                .hostile
                .withheld
                .push((req.query_get("device"), req.query_get("kind"))),
            _ => {
                let held: Vec<String> = store
                    .records
                    .iter()
                    .filter(|(_, r)| store.hostile.hides(r))
                    .map(|(id, _)| id.clone())
                    .collect();
                store.hostile.withheld.clear();
                for id in held {
                    let seq = store.advance();
                    if let Some(r) = store.records.get_mut(&id) {
                        r.seq = seq;
                    }
                }
            }
        }
    }
    drop(s);
    if act == "serve" && !served {
        return error(404, "no_record", "no store kept that write", None);
    }
    app.woken.notify_all();
    Resp::json(200, &Json::map([("act", Json::str(act))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-CST-20: a hint pushes fixed text and the item's link, once a
    /// hint, never again while it stays.
    #[test]
    fn r_cst_20_a_push_is_fixed_text_and_the_items_link() {
        let id = "ab".repeat(32);
        assert_eq!(
            push_for("needs_you", None, &id),
            Some(Push {
                text: "A decision needs you",
                link: format!("https://keys.gruntas.com/inbox?item={id}")
            })
        );
        assert_eq!(
            push_for("finished", Some("none"), &id).map(|p| p.text),
            Some("An agent finished")
        );
        assert_eq!(
            push_for("needs_you", Some("needs_you"), &id),
            None,
            "a list rewritten while its decision waits pushes once"
        );
        assert_eq!(push_for("none", None, &id), None);
    }

    fn wait(query: &str) -> Result<Duration, u16> {
        let mut body = std::io::empty();
        let req = Req {
            method: "GET".into(),
            path: "/".into(),
            query: query.into(),
            headers: Vec::new(),
            host: String::new(),
            remote: String::new(),
            body: &mut body,
        };
        wait_of(&req).map_err(|r| r.status)
    }

    /// R-CST-5: an empty poll is held 25 seconds at most, and that when no
    /// wait is named.
    #[test]
    fn r_cst_5_a_poll_is_held_25_seconds_at_most() {
        assert_eq!(wait("since=3"), Ok(Duration::from_secs(25)));
        assert_eq!(wait("since=3&wait=99"), Ok(Duration::from_secs(25)));
        assert_eq!(wait("since=3&wait=2"), Ok(Duration::from_secs(2)));
        assert_eq!(wait("since=3&wait=0"), Ok(Duration::ZERO));
        assert_eq!(wait("wait=soon"), Err(422));
    }
}
