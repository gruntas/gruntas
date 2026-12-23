//! The add link's keyless pairing request (the onboarding-link spec, D7,
//! D10, D12, D14, R-ONB2-18), as `gruntas-core/tests/fixtures/add_link_wire.json`
//! pins it for the registry (gruntas/cloud C01) and this stand-in alike:
//!
//!   POST /v1/pairing_links                 keyless: the new machine (B) opens
//!                                          a request by the route it drew
//!   GET  /v1/pairing_links/:route          a browser device reads it; after
//!                                          the claim, the claimer's devices
//!   POST /v1/pairing_links/:route/claim    a browser device routes it to its
//!                                          person, once
//!   GET  /v1/pairing_mailboxes/:mailbox    keyless: B's poll, by the slug only
//!                                          B was handed
//!   POST /v1/pairing_links/:route/machine_claim
//!                                          one of the claimer's machines
//!                                          claims the add (B03); the first
//!                                          claim is kept and answered to all
//!   PUT  /v1/pairing_mailboxes/:mailbox/:step  keyless: B's steps of the
//!                                          pairing a claimer's machine opened
//!                                          for the route (join, confirmation,
//!                                          acknowledgement)
//!   DELETE /v1/pairing_mailboxes/:mailbox/pairing  B ends that pairing
//!
//! The registry never sees the code or B's key hash: they stay in the link's
//! fragment. A request lives ten minutes; a route names one request for an
//! hour, so it is never reopened under a page still showing it. A person
//! with no device list yet (a first-ever machine, D12) reads and claims
//! with their session alone; anyone with a list signs as a browser device.
//! The registry's session is the person's signed-in web session, never an
//! API key, and a call it alone authorises is same-origin only; the
//! stand-in has no web session, so it takes a key that speaks for no
//! device as one.

use crate::devices::{Caller, caller_of, signed_device};
use crate::encode::Json;
use crate::errors::{error, invalid, not_found};
use crate::http::{Req, Resp};
use crate::json::Value;
use crate::store::{App, rfc3339_nano};
use crate::sync::{SyncStore, burst_under};
use gruntas_client::add_link::Route;
use jiff::{SignedDuration, Timestamp};

const LIFETIME: SignedDuration = SignedDuration::from_mins(10);
/// How long a request is kept past its lifetime: its route stays taken and
/// a late poll reads expired.
const GRACE: SignedDuration = SignedDuration::from_hours(1);
const POLL_INTERVAL: i64 = 2;
/// Opens a minute per IP, reads and claims a minute per browser device
/// (R-ONB2-18), and keyless misses a minute per IP: a poll that finds its
/// mailbox is never counted, so machines behind one address don't starve
/// each other. The limit caps what misses cost; what stops guessing is the
/// slug's 256 bits (and a credential id's length).
const OPENS_PER_MINUTE: usize = 10;
const FETCHES_PER_MINUTE: usize = 30;
pub(crate) const KEYLESS_MISSES_PER_MINUTE: usize = 60;
/// A sign-in's code, by form only (1 to 32 ASCII letters, digits and `-`):
/// whether one is waiting is the approval's to say, so a keyless open is
/// no oracle for codes.
const MAX_SIGN_IN_CHARS: usize = 32;
const MAX_NAME_CHARS: usize = 64;
const MAX_OS_CHARS: usize = 32;

#[derive(Clone)]
pub struct PairingLink {
    pub route: String,
    /// B's poll: separate from the route, which the page and the registry
    /// see, and handed to B alone.
    pub mailbox: String,
    pub name: String,
    pub os: String,
    /// The code of B's keyless sign-in (`POST /v1/cli/authorizations`),
    /// which the machine that adds B approves (OC01). Shown to the
    /// claimer's devices only.
    pub sign_in: String,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub claim: Option<Claim>,
    /// The first machine's claim to act on the add (`add_machine::Claim`),
    /// kept as it was sent: the registry never checks its signature, the
    /// machines do.
    pub machine_claim: Option<MachineClaim>,
}

#[derive(Clone)]
pub struct MachineClaim {
    pub machine: String,
    pub act: String,
    pub signature: String,
}

/// How the stand-in misbehaves for a test (`POST /_pairing_links/hostile`):
/// each machine's claim answered as the kept one, and the sign-in shown to
/// machines swapped for another.
#[derive(Default)]
pub struct Hostile {
    pub split_claims: bool,
    pub sign_in: Option<String>,
    /// Every machine claim answered with none kept (`machine_claim: null`).
    pub withhold_claim: bool,
    /// Every person said to have no machine yet (`first_machine: true`),
    /// and a listed person's session taken as a listless one's, so a
    /// person with machines can claim as a first-ever machine's browser.
    pub first_machine: bool,
}

#[derive(Clone)]
pub struct Claim {
    pub person: String,
    pub claimed_at: Timestamp,
    /// Whether the person had no machine on their list when it was claimed.
    pub first_machine: bool,
    /// A first-ever machine's claim only (D12): whether the browser that
    /// claimed it will pair as the person's first approver, once the
    /// machine has signed in, or skipped its passkey.
    pub approver: bool,
}

impl PairingLink {
    fn state(&self, now: Timestamp) -> &'static str {
        match (&self.claim, self.expires_at <= now) {
            (Some(_), _) => "claimed",
            (None, true) => "expired",
            (None, false) => "open",
        }
    }
}

/// Who reads or claims a request.
enum Viewer {
    Browser(Caller, String),
    /// A signed-in person with no device list: a first-ever machine's.
    Session(Caller),
    Machine(Caller, String),
}

impl Viewer {
    fn person(&self) -> &str {
        match self {
            Viewer::Browser(c, _) | Viewer::Session(c) | Viewer::Machine(c, _) => &c.person,
        }
    }

    /// What its reads and claims are counted against: the browser device,
    /// the person for a session (however many keys they hold), else the key.
    fn bucket(&self) -> String {
        match self {
            Viewer::Browser(_, d) => format!("device:{d}"),
            Viewer::Session(c) => format!("person:{}", c.person),
            Viewer::Machine(_, d) => format!("device:{d}"),
        }
    }
}

fn viewer(s: &mut SyncStore, req: &Req, body: &[u8]) -> Result<Viewer, Resp> {
    let who = caller_of(s, req)?;
    let listed = s
        .people
        .get(&who.person)
        .is_some_and(|p| !p.entries.is_empty())
        && !s.pairing_links_hostile.first_machine;
    if !listed && req.header("X-Krowk-Device").is_none() {
        return Ok(Viewer::Session(who));
    }
    let device = signed_device(s, req, &who, body)?;
    let kind = s
        .people
        .get(&who.person)
        .and_then(|p| p.device(&device))
        .map(|d| d.kind);
    match kind {
        Some("browser") => Ok(Viewer::Browser(who, device)),
        Some("device") => Ok(Viewer::Machine(who, device)),
        _ => Err(not_a_browser()),
    }
}

fn not_a_browser() -> Resp {
    error(
        403,
        "not_a_browser",
        "only a browser on your device list reads or claims a machine's add link",
        None,
    )
}

fn expired() -> Resp {
    error(
        410,
        "expired",
        "this add link has expired — on the new machine, run `gruntas` again for a new one",
        None,
    )
}

fn sweep(s: &mut SyncStore, now: Timestamp) {
    s.pairing_links.retain(|_, l| l.expires_at + GRACE > now);
}

fn serialize(l: &PairingLink, now: Timestamp) -> Json {
    serialize_for(l, now, None)
}

/// As a machine of the claimer reads it: with the kept machine claim, and
/// the sign-in a hostile stand-in swaps.
fn serialize_for(
    l: &PairingLink,
    now: Timestamp,
    machine: Option<(&Hostile, Option<&MachineClaim>)>,
) -> Json {
    let mut f = vec![
        ("route", Json::str(&l.route)),
        ("state", Json::str(l.state(now))),
        ("name", Json::str(&l.name)),
        ("os", Json::str(&l.os)),
        ("created_at", Json::str(rfc3339_nano(l.created_at))),
        ("expires_at", Json::str(rfc3339_nano(l.expires_at))),
    ];
    if let Some(c) = &l.claim {
        f.push(("first_machine", Json::Raw(c.first_machine.to_string())));
        if c.first_machine {
            // Whose list the new machine starts, for the browser's pairing
            // with it (its path and its SPAKE2 identities): the claimer's own.
            f.push(("user_id", Json::str(&c.person)));
            f.push(("approver", Json::Raw(c.approver.to_string())));
        }
        let sign_in = machine
            .and_then(|(h, _)| h.sign_in.as_deref())
            .unwrap_or(&l.sign_in);
        f.push(("sign_in", Json::str(sign_in)));
    }
    if let Some((h, kept)) = machine {
        let claim = kept
            .or(l.machine_claim.as_ref())
            .filter(|_| !h.withhold_claim)
            .map_or(Json::Null, |m| {
                Json::map([
                    ("machine", Json::str(&m.machine)),
                    ("act", Json::str(&m.act)),
                    ("signature", Json::str(&m.signature)),
                ])
            });
        f.push(("machine_claim", claim));
    }
    Json::map([(
        "pairing_link",
        Json::map_of(f.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
    )])
}

/// A text field of the body's `pairing_link`, trimmed, not blank, within its
/// length, with no control or invisible characters: it is shown on the
/// person's browser and machines.
fn text(given: &Value, field: &str, max: usize) -> Result<String, Resp> {
    let s = crate::pairing_requests::raw_text(given, field)?;
    crate::pairing_requests::check_text(&s, field, max)?;
    Ok(s)
}

fn sign_in_code(given: &Value) -> Result<String, Resp> {
    match given.get("sign_in").map(|m| &m.value) {
        Some(Value::Str(c))
            if (1..=MAX_SIGN_IN_CHARS).contains(&c.len())
                && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Ok(c.clone())
        }
        _ => Err(invalid("sign_in", "must be a sign-in's code")),
    }
}

/// POST /v1/pairing_links: keyless, so counted by IP.
pub fn open(app: &App, req: &mut Req) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 16)
            .map_err(|_| crate::errors::bad_request())?;
        let mut s = app.lock();
        let now = s.now();
        burst_under(
            &mut s.sync,
            &format!("ip:{}", req.remote),
            "pairing_links",
            now,
            OPENS_PER_MINUTE,
        )?;
        let v = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let given = v
            .get("pairing_link")
            .map(|m| m.value.clone())
            .filter(|v| matches!(v, Value::Obj(_)))
            .unwrap_or(Value::Null);
        let route = match given.get("route").map(|m| &m.value) {
            Some(Value::Str(r)) => Route::parse(r)
                .ok_or_else(|| invalid("route", "must be 13 symbols of lowercase base32"))?,
            _ => return Err(invalid("route", "must be a string")),
        };
        let (name, os) = (
            text(&given, "name", MAX_NAME_CHARS)?,
            text(&given, "os", MAX_OS_CHARS)?,
        );
        let sign_in = sign_in_code(&given)?;
        sweep(&mut s.sync, now);
        if s.sync.pairing_links.contains_key(route.as_str()) {
            return Err(error(
                409,
                "route_taken",
                "another add link already uses this route — draw a new one",
                None,
            ));
        }
        let l = PairingLink {
            route: route.to_string(),
            mailbox: crate::store::random_token(),
            name,
            os,
            sign_in,
            created_at: now,
            expires_at: now + LIFETIME,
            claim: None,
            machine_claim: None,
        };
        let body = Json::map([(
            "pairing_link",
            Json::map([
                ("route", Json::str(&l.route)),
                ("mailbox", Json::str(&l.mailbox)),
                ("state", Json::str("open")),
                ("created_at", Json::str(rfc3339_nano(l.created_at))),
                ("expires_at", Json::str(rfc3339_nano(l.expires_at))),
                ("poll_interval", Json::Int(POLL_INTERVAL)),
            ]),
        )]);
        s.sync.pairing_links.insert(l.route.clone(), l);
        Ok(Resp::json(201, &body))
    };
    run().unwrap_or_else(|r| r)
}

/// GET /v1/pairing_links/:route. Open, to a browser device (or a listless
/// session); claimed, to the claimer's devices alone, with the sign-in and
/// whether B is the first machine. Anyone else reads it as not there.
pub fn show(app: &App, req: &Req, route: &str) -> Resp {
    let run = || -> Result<Resp, Resp> {
        let mut s = app.lock();
        let now = s.now();
        let v = viewer(&mut s.sync, req, b"")?;
        burst_under(
            &mut s.sync,
            &v.bucket(),
            "pairing_link_fetches",
            now,
            FETCHES_PER_MINUTE,
        )?;
        sweep(&mut s.sync, now);
        let l = s.sync.pairing_links.get(route).ok_or_else(not_found)?;
        match &l.claim {
            Some(c) if c.person != v.person() => Err(not_found()),
            Some(_) if matches!(v, Viewer::Machine(..)) => Ok(Resp::json(
                200,
                &serialize_for(l, now, Some((&s.sync.pairing_links_hostile, None))),
            )),
            Some(_) => Ok(Resp::json(200, &serialize(l, now))),
            None if matches!(v, Viewer::Machine(..)) => Err(not_a_browser()),
            None if l.expires_at <= now => Err(expired()),
            // A listless session is told before it claims that it would add
            // a first machine (D12), so a person with machines never spends
            // a link by reading it; their session alone reads nothing.
            None if matches!(v, Viewer::Session(..)) => {
                let Json::Obj(mut outer) = serialize(l, now) else {
                    unreachable!("a link serializes to an object")
                };
                if let Some((_, Json::Obj(fields))) = outer.first_mut() {
                    fields.push((
                        "first_machine".into(),
                        Json::Raw(first_machine(&s.sync, v.person()).to_string()),
                    ));
                }
                Ok(Resp::json(200, &Json::Obj(outer)))
            }
            None => Ok(Resp::json(200, &serialize(l, now))),
        }
    };
    run().unwrap_or_else(|r| r)
}

/// POST /v1/pairing_links/:route/claim: one claim a request, by a browser
/// device of the person's (or their session, before they have a list).
pub fn claim(app: &App, req: &mut Req, route: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 16)
            .map_err(|_| crate::errors::bad_request())?;
        let mut s = app.lock();
        let now = s.now();
        let v = viewer(&mut s.sync, req, &body)?;
        if matches!(v, Viewer::Machine(..)) {
            return Err(not_a_browser());
        }
        burst_under(
            &mut s.sync,
            &v.bucket(),
            "pairing_link_fetches",
            now,
            FETCHES_PER_MINUTE,
        )?;
        sweep(&mut s.sync, now);
        let person = v.person().to_owned();
        let first_machine = first_machine(&s.sync, &person);
        // `{"claim": {"approver": bool}}`, a session's alone: no body is no.
        let approver = matches!(v, Viewer::Session(..)) && first_machine && approver_of(&body)?;
        let l = s.sync.pairing_links.get_mut(route).ok_or_else(not_found)?;
        // Claimed by someone else reads as not there, as a fetch does.
        match &l.claim {
            Some(c) if c.person != person => return Err(not_found()),
            Some(_) => {
                return Err(error(
                    409,
                    "already_claimed",
                    "this add link was already approved",
                    None,
                ));
            }
            None => {}
        }
        if l.expires_at <= now {
            return Err(expired());
        }
        l.claim = Some(Claim {
            person,
            claimed_at: now,
            first_machine,
            approver,
        });
        Ok(Resp::json(200, &serialize(l, now)))
    };
    run().unwrap_or_else(|r| r)
}

/// Whether `person` has no machine on their list: a first-ever machine's.
fn first_machine(s: &SyncStore, person: &str) -> bool {
    s.pairing_links_hostile.first_machine
        || !s
            .people
            .get(person)
            .is_some_and(|p| p.devices.iter().any(|d| d.kind == "device" && d.active()))
}

/// A claim body's `claim.approver`: absent (no body) is false.
fn approver_of(body: &[u8]) -> Result<bool, Resp> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(false);
    }
    let v = crate::json::parse(body).ok_or_else(crate::errors::bad_request)?;
    match v
        .get("claim")
        .and_then(|c| c.value.get("approver"))
        .map(|m| &m.value)
    {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid("approver", "must be true or false")),
    }
}

/// One `machine_claim` field, lowercase hex of `len` bytes.
fn claim_hex(given: &Value, field: &str, len: usize) -> Result<String, Resp> {
    match given.get(field).map(|m| &m.value) {
        Some(Value::Str(h))
            if h.len() == 2 * len
                && h.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            Ok(h.clone())
        }
        _ => Err(invalid(
            field,
            &format!("must be {len} bytes of lowercase hex"),
        )),
    }
}

/// POST /v1/pairing_links/:route/machine_claim (B03): one of the claimer's
/// machines, signing, claims the add it was ordered: the first claim a
/// request is kept, and every claim is answered with the kept one, so each
/// machine reads whether it is its own. Only once the request is claimed,
/// by the caller's person; anyone else reads it as not there.
pub fn machine_claim(app: &App, req: &mut Req, route: &str) -> Resp {
    let mut run = || -> Result<Resp, Resp> {
        let body = req
            .read_body(1 << 16)
            .map_err(|_| crate::errors::bad_request())?;
        let mut s = app.lock();
        let now = s.now();
        let v = viewer(&mut s.sync, req, &body)?;
        let Viewer::Machine(_, device) = &v else {
            return Err(error(
                403,
                "not_a_machine",
                "only one of your machines claims an add",
                None,
            ));
        };
        let device = device.clone();
        burst_under(
            &mut s.sync,
            &v.bucket(),
            "pairing_link_fetches",
            now,
            FETCHES_PER_MINUTE,
        )?;
        let parsed = crate::json::parse(&body).ok_or_else(crate::errors::bad_request)?;
        let given = parsed
            .get("machine_claim")
            .map(|m| m.value.clone())
            .filter(|v| matches!(v, Value::Obj(_)))
            .unwrap_or(Value::Null);
        let claim = MachineClaim {
            machine: claim_hex(&given, "machine", 16)?,
            act: claim_hex(&given, "act", 32)?,
            signature: claim_hex(&given, "signature", 64)?,
        };
        if claim.machine != device {
            return Err(error(
                403,
                "device_mismatch",
                "a machine claims an add for itself",
                None,
            ));
        }
        sweep(&mut s.sync, now);
        let person = v.person().to_owned();
        let split = s.sync.pairing_links_hostile.split_claims;
        let l = s.sync.pairing_links.get_mut(route).ok_or_else(not_found)?;
        if l.claim.as_ref().is_none_or(|c| c.person != person) {
            return Err(not_found());
        }
        if l.machine_claim.is_none() {
            l.machine_claim = Some(claim.clone());
        }
        let l = l.clone();
        let kept = split.then_some(&claim);
        Ok(Resp::json(
            200,
            &serialize_for(&l, now, Some((&s.sync.pairing_links_hostile, kept))),
        ))
    };
    run().unwrap_or_else(|r| r)
}

/// The pairing opened for the request at `route`, whose mailbox is
/// `slug`, by its slug. There is one, but a stand-in that splits claims
/// opens one per claiming machine: then the one B joined unless it ended,
/// else the oldest live one still waiting for a joiner, else the newest.
fn opened_for(s: &SyncStore, route: &str, slug: &str) -> Option<String> {
    let joiner = format!("link:{slug}");
    let mut opened: Vec<&crate::pairings::Pairing> = s
        .pairings
        .values()
        .filter(|p| p.link.as_deref() == Some(route))
        .collect();
    opened.sort_by_key(|p| p.order);
    let dead = |p: &&&crate::pairings::Pairing| p.state == crate::pairings::State::Dead;
    let joined = opened
        .iter()
        .find(|p| !dead(p) && p.joiner_key.as_deref() == Some(joiner.as_str()));
    joined
        .or_else(|| {
            opened
                .iter()
                .find(|p| p.live() && p.joiner_message.is_none())
        })
        .or(opened.last())
        .map(|p| p.slug.clone())
}

/// Whether the request at `route` is claimed by `person`, within ten
/// minutes of the claim, and `machine` holds its kept machine claim: what
/// opens its pairing.
pub(crate) fn claimed_by(
    s: &SyncStore,
    route: &str,
    person: &str,
    machine: &str,
    now: Timestamp,
) -> bool {
    s.pairing_links.get(route).is_some_and(|l| {
        l.claim
            .as_ref()
            .is_some_and(|c| c.person == person && c.claimed_at + LIFETIME > now)
            && (s.pairing_links_hostile.split_claims
                || l.machine_claim
                    .as_ref()
                    .is_some_and(|m| m.machine == machine))
    })
}

/// POST /_pairing_links/hostile?split_claims=1&sign_in=<code>&withhold_claim=1&first_machine=1: the
/// stand-in misbehaves as a hostile registry would; no parameters, it
/// behaves again.
pub fn hostile(app: &App, req: &Req) -> Resp {
    let mut s = app.lock();
    let sign_in = req.query_get("sign_in");
    s.sync.pairing_links_hostile = Hostile {
        split_claims: req.query_get("split_claims") == "1",
        sign_in: (!sign_in.is_empty()).then_some(sign_in),
        withhold_claim: req.query_get("withhold_claim") == "1",
        first_machine: req.query_get("first_machine") == "1",
    };
    Resp::empty(204)
}

/// GET /v1/pairing_mailboxes/:mailbox: keyless, the slug is B's capability.
/// After the claim, for ten minutes from it, it carries the person's
/// machines, by the names their list gives them and whether each is online
/// (untrusted text: B cleans it before printing); and whether B is their
/// first. Then the names stop: a claim grants them for the wait, not as a
/// standing feed. A miss is counted against the caller's IP.
pub fn mailbox(app: &App, req: &Req, slug: &str) -> Resp {
    let mut s = app.lock();
    let now = s.now();
    sweep(&mut s.sync, now);
    let Some(l) = s
        .sync
        .pairing_links
        .values()
        .find(|l| !slug.is_empty() && l.mailbox == slug)
    else {
        if let Err(r) = burst_under(
            &mut s.sync,
            &format!("ip:{}", req.remote),
            "pairing_mailbox_misses",
            now,
            KEYLESS_MISSES_PER_MINUTE,
        ) {
            return r;
        }
        return not_found();
    };
    let mut f = vec![
        ("state", Json::str(l.state(now))),
        ("expires_at", Json::str(rfc3339_nano(l.expires_at))),
        ("poll_interval", Json::Int(POLL_INTERVAL)),
    ];
    if let Some(c) = &l.claim {
        let live = c.claimed_at + LIFETIME > now;
        let machines = s
            .sync
            .people
            .get(&c.person)
            .filter(|_| live)
            .map(|p| {
                p.devices
                    .iter()
                    .filter(|d| d.kind == "device" && d.active())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let machines = machines
            .into_iter()
            .map(|d| {
                Json::map([
                    ("name", Json::str(&d.name)),
                    (
                        "online",
                        Json::Raw(
                            s.sync
                                .presences
                                .get(&d.id)
                                .is_some_and(|p| p.expires_at > now)
                                .to_string(),
                        ),
                    ),
                ])
            })
            .collect();
        f.push(("first_machine", Json::Raw(c.first_machine.to_string())));
        f.push(("approver", Json::Raw(c.approver.to_string())));
        f.push(("machines", Json::Arr(machines)));
    }
    // The pairing a claimer's machine opened for this request (D7 step 5),
    // with the person it is for: B's SPAKE2 identities name them, so a
    // registry that lies here only fails the pairing.
    if let Some(p) = opened_for(&s.sync, &l.route, slug).and_then(|id| s.sync.pairings.get(&id)) {
        let Json::Obj(mut fields) = crate::pairings::serialize(p) else {
            unreachable!("a pairing serializes to an object")
        };
        fields.push(("user_id".into(), Json::str(&p.person)));
        f.push(("pairing", Json::Obj(fields)));
    }
    Resp::json(
        200,
        &Json::map([(
            "pairing_mailbox",
            Json::map_of(f.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
        )]),
    )
}

/// The request a mailbox slug names, counted as a miss when none.
fn by_mailbox(s: &mut SyncStore, req: &Req, slug: &str, now: Timestamp) -> Result<String, Resp> {
    sweep(s, now);
    match s
        .pairing_links
        .values()
        .find(|l| !slug.is_empty() && l.mailbox == slug)
    {
        Some(l) => Ok(l.route.clone()),
        None => {
            burst_under(
                s,
                &format!("ip:{}", req.remote),
                "pairing_mailbox_misses",
                now,
                KEYLESS_MISSES_PER_MINUTE,
            )?;
            Err(not_found())
        }
    }
}

/// PUT /v1/pairing_mailboxes/:mailbox/:step: B's steps, keyless, of the
/// pairing opened for its request, in turn as any joiner's. The slug is
/// B's only authority, and its later steps must come by it too.
pub fn mailbox_step(app: &App, req: &mut Req, slug: &str, step: &str) -> Resp {
    use crate::pairings::{MAX_ACK_BYTES, MAX_CONFIRMATION_BYTES, MAX_MESSAGE_BYTES};
    let mut run = || -> Result<Resp, Resp> {
        let (field, max) = match step {
            "join" => ("joiner_message", MAX_MESSAGE_BYTES),
            "confirmation" => ("joiner_confirmation", MAX_CONFIRMATION_BYTES),
            "acknowledgement" => ("joiner_ack", MAX_ACK_BYTES),
            _ => return Err(not_found()),
        };
        let body = crate::pairings::read_body(req)?;
        let bytes = crate::pairings::blob(&body, field, max)?;
        let mut s = app.lock();
        let now = s.now();
        let route = by_mailbox(&mut s.sync, req, slug, now)?;
        let joiner = format!("link:{slug}");
        let id = opened_for(&s.sync, &route, slug).ok_or_else(not_found)?;
        let p = s.sync.pairings.get_mut(&id).ok_or_else(not_found)?;
        let from_side =
            field == "joiner_message" || p.joiner_key.as_deref() == Some(joiner.as_str());
        crate::pairings::advance(p, now, from_side, field, bytes, &joiner)
    };
    run().unwrap_or_else(|r| r)
}

/// DELETE /v1/pairing_mailboxes/:mailbox/pairing: B's failure report,
/// ending the pairing at once and for good.
pub fn mailbox_end(app: &App, req: &Req, slug: &str) -> Resp {
    let run = || -> Result<Resp, Resp> {
        let mut s = app.lock();
        let now = s.now();
        let route = by_mailbox(&mut s.sync, req, slug, now)?;
        let id = opened_for(&s.sync, &route, slug).ok_or_else(not_found)?;
        let p = s.sync.pairings.get_mut(&id).ok_or_else(not_found)?;
        let over = p.gone(now) || p.state == crate::pairings::State::Done;
        p.state = crate::pairings::State::Dead;
        if over {
            return Err(crate::pairings::gone(&p.slug));
        }
        Ok(Resp::empty(204))
    };
    run().unwrap_or_else(|r| r)
}

/// What the stand-in routes here, under `/v1`.
pub fn route(app: &App, req: &mut Req, m: &str, segs: &[&str]) -> Option<Resp> {
    let get = m == "GET" || m == "HEAD";
    Some(match (m, segs) {
        ("POST", ["pairing_links"]) => open(app, req),
        (_, ["pairing_links", route]) if get => show(app, req, route),
        ("POST", ["pairing_links", route, "claim"]) => claim(app, req, route),
        ("POST", ["pairing_links", route, "machine_claim"]) => machine_claim(app, req, route),
        (_, ["pairing_mailboxes", slug]) if get => mailbox(app, req, slug),
        ("PUT", ["pairing_mailboxes", slug, step]) => mailbox_step(app, req, slug, step),
        ("DELETE", ["pairing_mailboxes", slug, "pairing"]) => mailbox_end(app, req, slug),
        (_, ["browser_blobs", id]) => crate::browser_blobs::route(app, req, m, id)?,
        _ => return None,
    })
}
