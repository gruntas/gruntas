//! The add link's registry side on the stand-in (the onboarding-link spec,
//! D7, D10–D12, D14, R-ONB2-18): the keyless request, its fetch and claim
//! by a browser device, the new machine's mailbox with the person's
//! machines after the claim, and a browser's restore blob — each response
//! and refusal held to the shape `add_link_wire.json` pins, which the
//! registry (gruntas/cloud C01, C03) is held to as well.

mod common;

use common::*;
use gruntas_api::Client;
use gruntas_api::client::RequestSigner as _;
use gruntas_api::sync::ListPost;
use gruntas_client::add_link::Route;
use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use jiff::SignedDuration;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicI64, Ordering};

const T: u64 = 1_790_000_000;

fn wire() -> Value {
    serde_json::from_str(include_str!(
        "../../gruntas-core/tests/fixtures/add_link_wire.json"
    ))
    .unwrap()
}

/// One of the fixture's `limits`: the stand-in is held to the numbers the
/// registry reads.
fn limit(name: &str) -> usize {
    wire()["limits"][name]
        .as_u64()
        .unwrap_or_else(|| panic!("limits.{name}")) as usize
}

fn secs(seconds: usize) -> SignedDuration {
    SignedDuration::from_secs(seconds as i64)
}

/// A value's shape: its keys and their types, all the way down, without the
/// values the fixture only gives as examples. A refusal's `details` is keyed
/// by the field refused, which the fixture writes `<field>`.
fn shape(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| (k.clone(), if k == "details" { fields(v) } else { shape(v) }))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.first().map(shape).into_iter().collect()),
        Value::String(_) => json!("string"),
        Value::Number(_) => json!("number"),
        Value::Bool(_) => json!("bool"),
        Value::Null => json!("null"),
    }
}

fn fields(v: &Value) -> Value {
    Value::Object(
        v.as_object()
            .unwrap()
            .values()
            .map(|v| ("<field>".to_owned(), shape(v)))
            .collect(),
    )
}

fn assert_shape(r: &Response, endpoint: &str) {
    let want = &wire()["endpoints"][endpoint]["response"];
    assert_eq!(
        r.status,
        want["status"].as_u64().unwrap() as u16,
        "{endpoint}: {}",
        r.text()
    );
    if want.get("body").is_some() {
        assert_eq!(
            shape(&r.json()),
            shape(&want["body"]),
            "{endpoint}'s shape: {}",
            r.text()
        );
    }
}

/// A refusal with the status, code and shape the fixture names.
fn assert_refusal(r: &Response, name: &str) {
    let w = wire();
    let want = &w["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == name)
        .unwrap()["response"];
    assert_eq!(
        r.status,
        want["status"].as_u64().unwrap() as u16,
        "{name}: {}",
        r.text()
    );
    assert_eq!(r.code(), name, "{}", r.text());
    assert_eq!(shape(&r.json()), shape(&want["body"]), "{name}'s shape");
}

/// One device's keys, to sign as it.
struct Keys {
    device: DeviceKey,
    signing: SigningKey,
}

impl Keys {
    fn new() -> Keys {
        Keys {
            device: DeviceKey::generate(),
            signing: SigningKey::generate(),
        }
    }
    fn subject(&self, kind: Kind, name: &str) -> Subject {
        Subject {
            kind,
            name: name.into(),
            os: "linux".into(),
            device: self.device.public(),
            signing: self.signing.public(),
        }
    }
    fn signer(&self) -> DeviceSigner {
        DeviceSigner::new(
            self.device.id(),
            SigningKey::from_secret(&*self.signing.secret_bytes()).unwrap(),
        )
    }
}

/// A person with a list: the machine that started it, signed in under its
/// own key, and a browser device it added, held by the person's session.
struct Person {
    base: String,
    machine: Keys,
    browser: Keys,
}

fn person(s: &Server, base: &str) -> Person {
    let (machine, browser) = (Keys::new(), Keys::new());
    let (chain, start) = Chain::start(
        machine.subject(Kind::Device, "laptop"),
        &machine.signing,
        None,
        T,
    )
    .unwrap();
    let hexed = |b: &gruntas_client::device_chain::Batch| ListPost {
        entries: b
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: Vec::new(),
        wraps: b
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    };
    let client =
        Client::new(&s.at("/v1"), &format!("{base}#laptop")).signed_by(machine.signer().shared());
    client.init_device_list(&hexed(&start)).unwrap();
    let (_, added) = chain
        .batch(
            &start.newest,
            vec![Change::Add(browser.subject(Kind::Browser, "Firefox"))],
            machine.device.id(),
            &machine.signing,
            T + 1,
        )
        .unwrap();
    client.append_device_list(&hexed(&added)).unwrap();
    Person {
        base: base.into(),
        machine,
        browser,
    }
}

impl Person {
    fn machine_client(&self, s: &Server) -> Client {
        Client::new(&s.at("/v1"), &format!("{}#laptop", self.base))
            .signed_by(self.machine.signer().shared())
    }
    /// A call from the person's browser: their session, signed by the browser device.
    fn browser(&self, s: &Server, method: &str, path: &str, body: &str) -> Response {
        signed(
            s,
            method,
            path,
            &format!("{}#browser", self.base),
            &self.browser,
            body,
        )
    }
    fn machine(&self, s: &Server, method: &str, path: &str) -> Response {
        self.machine_with(s, method, path, "")
    }
    fn machine_with(&self, s: &Server, method: &str, path: &str, body: &str) -> Response {
        signed(
            s,
            method,
            path,
            &format!("{}#laptop", self.base),
            &self.machine,
            body,
        )
    }
}

/// Each signature at its own millisecond, so no two read as a replay.
fn at() -> String {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now = jiff::Timestamp::now().as_millisecond();
    let last = LAST
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |last| {
            Some(now.max(last + 1))
        })
        .unwrap();
    now.max(last + 1).to_string()
}

/// A request signed as `keys`' device, as the registry checks it (v2 lines).
fn signed(s: &Server, method: &str, path: &str, token: &str, keys: &Keys, body: &str) -> Response {
    let at = at();
    let device = keys.device.id().to_string();
    let origin = s.url.to_ascii_lowercase();
    let message = format!(
        "krowk/registry/v2\n{method}\n{path}\n{at}\n{}\n{device}\n{origin}",
        e2e::hex(&Sha256::digest(body.as_bytes()))
    );
    let signature = e2e::hex(&keys.signer().sign(message.as_bytes()));
    let bearer = format!("Bearer {token}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Content-Type", "application/json"),
        ("X-Krowk-Device", device.as_str()),
        ("X-Krowk-Timestamp", at.as_str()),
        ("X-Krowk-Signature", signature.as_str()),
        ("X-Krowk-Signature-Version", "2"),
    ];
    send(method, &s.at(path), &headers, body.as_bytes())
}

/// The new machine's keyless sign-in: its code.
fn sign_in(s: &Server) -> String {
    let r = send("POST", &s.at("/v1/cli/authorizations"), &[], b"");
    assert_eq!(r.status, 201, "{}", r.text());
    str_of(&r.json(), "code").to_owned()
}

fn open_as(s: &Server, route: &str, name: &str, sign_in: &str) -> Response {
    open_with(s, route, name, "macOS", sign_in)
}

fn open_with(s: &Server, route: &str, name: &str, os: &str, sign_in: &str) -> Response {
    let body =
        json!({"pairing_link": {"route": route, "name": name, "os": os, "sign_in": sign_in}})
            .to_string();
    send(
        "POST",
        &s.at("/v1/pairing_links"),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
}

/// B opens a request: its route, mailbox slug and sign-in code.
fn open(s: &Server) -> (String, String, String) {
    let (route, code) = (Route::generate().to_string(), sign_in(s));
    let r = open_as(s, &route, "studio-mac", &code);
    assert_shape(&r, "open");
    (
        route,
        r.json()["pairing_link"]["mailbox"]
            .as_str()
            .unwrap()
            .to_owned(),
        code,
    )
}

fn mailbox(s: &Server, slug: &str) -> Response {
    send(
        "GET",
        &s.at(&format!("/v1/pairing_mailboxes/{slug}")),
        &[],
        b"",
    )
}

#[test]
fn r_onb2_18_a_request_opens_is_read_claimed_and_tells_its_mailbox() {
    let s = Server::new();
    let p = person(&s, "krowk_sk_b02a");
    p.machine_client(&s).put_presence(b"laptop", 30).unwrap();
    let (route, slug, code) = open(&s);
    assert_eq!(
        slug.len(),
        64,
        "a mailbox slug is 256 random bits, apart from the route"
    );

    let r = mailbox(&s, &slug);
    assert_shape(&r, "mailbox_open");
    assert_eq!(r.json()["pairing_mailbox"]["state"], "open");

    let path = format!("/v1/pairing_links/{route}");
    let r = p.browser(&s, "GET", &path, "");
    assert_shape(&r, "fetch");
    let link = &r.json()["pairing_link"];
    assert_eq!(
        (
            link["state"].as_str(),
            link["name"].as_str(),
            link["os"].as_str()
        ),
        (Some("open"), Some("studio-mac"), Some("macOS"))
    );
    assert!(
        link.get("sign_in").is_none(),
        "the sign-in is the claimer's alone"
    );

    let r = p.browser(&s, "POST", &format!("{path}/claim"), "");
    assert_shape(&r, "claim");
    assert_eq!(r.json()["pairing_link"]["sign_in"], code.as_str());
    assert_eq!(r.json()["pairing_link"]["first_machine"], false);

    let r = p.machine(&s, "GET", &path);
    assert_shape(&r, "fetch_claimed");
    assert_eq!(
        r.json()["pairing_link"]["sign_in"],
        code.as_str(),
        "the machine that adds B reads the sign-in it approves"
    );

    let r = mailbox(&s, &slug);
    assert_shape(&r, "mailbox_claimed");
    assert_eq!(
        r.json()["pairing_mailbox"]["machines"],
        json!([{"name": "laptop", "online": true}]),
        "the person's machines, by their list's names, with the browser left out"
    );
    assert_eq!(r.json()["pairing_mailbox"]["first_machine"], false);

    // Ten minutes from the claim a claimed request still reads claimed to
    // B, but the names stop: they were for the wait.
    s.advance(secs(limit("lifetime_seconds")));
    let m = mailbox(&s, &slug).json();
    assert_eq!(
        (
            m["pairing_mailbox"]["state"].as_str(),
            &m["pairing_mailbox"]["machines"]
        ),
        (Some("claimed"), &json!([]))
    );
}

#[test]
fn r_onb2_18_one_open_request_per_route_and_one_claim_per_request() {
    let s = Server::new();
    let (p, other) = (person(&s, "krowk_sk_b02b"), person(&s, "krowk_sk_b02c"));
    let (route, _, _) = open(&s);
    assert_refusal(&open_as(&s, &route, "another", &sign_in(&s)), "route_taken");

    let path = format!("/v1/pairing_links/{route}");
    assert_refusal(&p.machine(&s, "GET", &path), "not_a_browser");
    assert_refusal(
        &p.machine(&s, "POST", &format!("{path}/claim")),
        "not_a_browser",
    );
    assert_eq!(
        p.browser(&s, "POST", &format!("{path}/claim"), "").status,
        200
    );
    assert_refusal(
        &p.browser(&s, "POST", &format!("{path}/claim"), ""),
        "already_claimed",
    );
    assert_refusal(
        &other.browser(&s, "POST", &format!("{path}/claim"), ""),
        "not_found",
    );
    assert_refusal(&other.browser(&s, "GET", &path, ""), "not_found");
    assert_refusal(&other.machine(&s, "GET", &path), "not_found");
    assert_refusal(
        &p.browser(&s, "GET", "/v1/pairing_links/0000000000000", ""),
        "not_found",
    );
    assert_refusal(&mailbox(&s, "nope"), "not_found");
}

/// B03: one of the claimer's machines claims the add; the first claim is
/// kept, and every claim is answered with it.
#[test]
fn b03_a_machine_claim_is_kept_once_and_answered_to_every_claimer() {
    let s = Server::new();
    let (p, other) = (person(&s, "krowk_sk_b03a"), person(&s, "krowk_sk_b03b"));
    let (route, _, _) = open(&s);
    let path = format!("/v1/pairing_links/{route}/machine_claim");
    let me = p.machine.device.id().to_string();
    let claim = |machine: &str, act: char| {
        json!({ "machine_claim": { "machine": machine, "act": act.to_string().repeat(64), "signature": "c".repeat(128) } }).to_string()
    };
    let as_machine = |who: &Person, body: &str| {
        signed(
            &s,
            "POST",
            &path,
            &format!("{}#laptop", who.base),
            &who.machine,
            body,
        )
    };
    // Not yet routed to the person: not there.
    assert_refusal(&as_machine(&p, &claim(&me, 'a')), "not_found");
    assert_eq!(
        p.browser(&s, "POST", &format!("/v1/pairing_links/{route}/claim"), "")
            .status,
        200
    );
    assert_refusal(
        &p.browser(
            &s,
            "POST",
            &path,
            &claim(&p.browser.device.id().to_string(), 'a'),
        ),
        "not_a_machine",
    );
    assert_refusal(
        &as_machine(&p, &claim(&"0".repeat(32), 'a')),
        "device_mismatch",
    );
    assert_refusal(&as_machine(&p, &claim("nothex", 'a')), "invalid");
    assert_refusal(
        &as_machine(&other, &claim(&other.machine.device.id().to_string(), 'a')),
        "not_found",
    );
    let r = as_machine(&p, &claim(&me, 'a'));
    assert_shape(&r, "machine_claim");
    assert_eq!(
        r.json()["pairing_link"]["machine_claim"]["act"],
        "a".repeat(64)
    );
    // A second claim is answered with the first, which a fetch reads too.
    let r = as_machine(&p, &claim(&me, 'b'));
    assert_eq!(
        r.json()["pairing_link"]["machine_claim"]["act"],
        "a".repeat(64),
        "the first claim is kept"
    );
    assert_eq!(
        p.machine(&s, "GET", &format!("/v1/pairing_links/{route}"))
            .json()["pairing_link"]["machine_claim"]["act"],
        "a".repeat(64)
    );
}

#[test]
fn r_onb2_18_a_request_lives_ten_minutes_and_its_route_an_hour_more() {
    let s = Server::new();
    let p = person(&s, "krowk_sk_b02d");
    let (route, slug, _) = open(&s);
    let path = format!("/v1/pairing_links/{route}");
    s.advance(secs(limit("lifetime_seconds")));
    assert_refusal(&p.browser(&s, "GET", &path, ""), "expired");
    assert_refusal(
        &p.browser(&s, "POST", &format!("{path}/claim"), ""),
        "expired",
    );
    assert_eq!(
        mailbox(&s, &slug).json()["pairing_mailbox"]["state"],
        "expired"
    );
    assert_refusal(&open_as(&s, &route, "again", &sign_in(&s)), "route_taken");
    s.advance(secs(
        limit("route_kept_seconds") - limit("lifetime_seconds"),
    ));
    assert_refusal(&mailbox(&s, &slug), "not_found");

    assert_eq!(
        open_as(&s, &route, "again", &sign_in(&s)).status,
        201,
        "an hour past its lifetime the route is free"
    );

    // A claim late in the request's life still gives B the names for the
    // wait, ten minutes from the claim.
    let (late, slug, _) = open(&s);
    s.advance(SignedDuration::from_mins(9));
    assert_eq!(
        p.browser(&s, "POST", &format!("/v1/pairing_links/{late}/claim"), "")
            .status,
        200
    );
    s.advance(SignedDuration::from_mins(2));
    assert_eq!(
        mailbox(&s, &slug).json()["pairing_mailbox"]["machines"],
        json!([{"name": "laptop", "online": false}])
    );
    s.advance(SignedDuration::from_mins(8));
    assert_eq!(
        mailbox(&s, &slug).json()["pairing_mailbox"]["machines"],
        json!([])
    );
}

#[test]
fn d12_a_person_with_no_list_reads_and_claims_with_their_session_and_b_is_first() {
    let s = Server::new();
    let (route, slug, code) = open(&s);
    let session_with = |method: &str, path: &str, body: &[u8]| {
        send(
            method,
            &s.at(path),
            &[("Authorization", "Bearer krowk_sk_b02e#browser")],
            body,
        )
    };
    let session = |method: &str, path: &str| session_with(method, path, b"");
    let path = format!("/v1/pairing_links/{route}");
    // Told before the claim that it would be their first machine.
    let r = session("GET", &path);
    assert_shape(&r, "fetch_first");
    assert_eq!(
        r.json()["pairing_link"]["first_machine"].as_bool(),
        Some(true)
    );
    let r = session_with(
        "POST",
        &format!("{path}/claim"),
        br#"{"claim": {"approver": true}}"#,
    );
    assert_shape(&r, "claim_first");
    assert_eq!(
        (
            r.json()["pairing_link"]["first_machine"].as_bool(),
            r.json()["pairing_link"]["sign_in"].as_str()
        ),
        (Some(true), Some(code.as_str()))
    );
    assert_eq!(r.json()["pairing_link"]["approver"].as_bool(), Some(true));
    let user = send(
        "GET",
        &s.at("/v1/key"),
        &[("Authorization", "Bearer krowk_sk_b02e#browser")],
        b"",
    )
    .json()["user_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        r.json()["pairing_link"]["user_id"].as_str(),
        Some(user.as_str()),
        "the claimer's own id"
    );
    let m = mailbox(&s, &slug).json();
    assert_eq!(
        (
            m["pairing_mailbox"]["first_machine"].as_bool(),
            &m["pairing_mailbox"]["machines"]
        ),
        (Some(true), &json!([]))
    );
    assert_eq!(
        m["pairing_mailbox"]["approver"].as_bool(),
        Some(true),
        "B waits for the browser's pairing"
    );

    // Skipped: no body, or `approver: false`, and B waits for none.
    let (skipped, slug, _) = open(&s);
    assert_eq!(
        session_with(
            "POST",
            &format!("/v1/pairing_links/{skipped}/claim"),
            br#"{"claim": {"approver": false}}"#
        )
        .json()["pairing_link"]["approver"]
            .as_bool(),
        Some(false)
    );
    assert_eq!(
        mailbox(&s, &slug).json()["pairing_mailbox"]["approver"].as_bool(),
        Some(false)
    );
    let (bad, _, _) = open(&s);
    assert_eq!(
        session_with(
            "POST",
            &format!("/v1/pairing_links/{bad}/claim"),
            br#"{"claim": {"approver": "yes"}}"#
        )
        .status,
        422
    );

    // Once a person has a list, only a browser device of theirs speaks.
    let p = person(&s, "krowk_sk_b02f");
    let (route, _, _) = open(&s);
    let r = send(
        "GET",
        &s.at(&format!("/v1/pairing_links/{route}")),
        &[("Authorization", &format!("Bearer {}#browser", p.base))],
        b"",
    );
    assert_refusal(&r, "signature_required");
    assert_refusal(
        &send(
            "GET",
            &s.at(&format!("/v1/pairing_links/{route}")),
            &[],
            b"",
        ),
        "unauthorized",
    );
    assert_refusal(
        &send(
            "POST",
            &s.at(&format!("/v1/pairing_links/{route}/claim")),
            &[],
            b"",
        ),
        "unauthorized",
    );
}

#[test]
fn r_onb2_18_an_open_is_checked() {
    let s = Server::new();
    let code = sign_in(&s);
    let r = open_as(&s, "7K2M9X4HQ3N8D", "desk", &code);
    assert_refusal(&r, "invalid");
    assert_eq!(
        r.json()["error"]["details"]["route"],
        json!(["must be 13 symbols of lowercase base32"])
    );
    let (long_name, long_os) = (
        "n".repeat(limit("max_name_chars") + 1),
        "o".repeat(limit("max_os_chars") + 1),
    );
    let long_code = "A".repeat(limit("max_sign_in_chars") + 1);
    for (name, os, sign_in, field) in [
        ("desk", "macOS", "NOPE NOPE", "sign_in"),
        ("desk", "macOS", "", "sign_in"),
        ("desk", "macOS", long_code.as_str(), "sign_in"),
        ("desk\u{202e}", "macOS", code.as_str(), "name"),
        ("\u{2028}desk", "macOS", code.as_str(), "name"),
        ("", "macOS", code.as_str(), "name"),
        (long_name.as_str(), "macOS", code.as_str(), "name"),
        ("desk", long_os.as_str(), code.as_str(), "os"),
    ] {
        let r = open_with(&s, "7k2m9x4hq3n8d", name, os, sign_in);
        assert_refusal(&r, "invalid");
        assert!(
            r.json()["error"]["details"].get(field).is_some(),
            "{field}: {}",
            r.text()
        );
    }
    let r = open_as(&s, "7k2m9x4hq3n8", "desk", &code);
    assert_refusal(&r, "invalid");
    assert!(
        r.json()["error"]["details"].get("route").is_some(),
        "{}",
        r.text()
    );
    // A sign-in is checked for its form alone: an open says nothing of
    // whether one is waiting on a code. (Each open above was counted.)
    s.advance(SignedDuration::from_mins(1));
    assert_eq!(
        open_as(&s, "7k2m9x4hq3n8d", "desk", "ZZZZ-ZZZZ").status,
        201
    );
}

#[test]
fn r_onb2_18_opens_and_fetches_are_rate_limited() {
    let s = Server::new();
    for _ in 0..limit("opens_per_minute_per_ip") {
        assert_eq!(
            open_as(&s, Route::generate().as_str(), "desk", &sign_in(&s)).status,
            201
        );
    }
    let r = open_as(&s, Route::generate().as_str(), "desk", &sign_in(&s));
    assert_refusal(&r, "too_many_requests");
    assert_eq!(r.header("Retry-After"), Some("60"));
    s.advance(SignedDuration::from_mins(1));
    let (route, slug, _) = open(&s);

    // Fetches and claims share one count a browser device.
    let p = person(&s, "krowk_sk_b02g");
    let path = format!("/v1/pairing_links/{route}");
    for _ in 1..limit("fetches_and_claims_per_minute_per_browser_device") {
        assert_eq!(p.browser(&s, "GET", &path, "").status, 200);
    }
    assert_refusal(
        &p.browser(&s, "POST", "/v1/pairing_links/0000000000000/claim", ""),
        "not_found",
    );
    assert_refusal(
        &p.browser(&s, "POST", &format!("{path}/claim"), ""),
        "too_many_requests",
    );
    assert_refusal(&p.browser(&s, "GET", &path, ""), "too_many_requests");

    // A person with no list is counted as one, however many keys they hold.
    let (route, _, _) = open(&s);
    let path = format!("/v1/pairing_links/{route}");
    for i in 0..limit("fetches_and_claims_per_minute_per_browser_device") {
        let key = format!("Bearer krowk_sk_b02j#k{}", i % 3);
        assert_eq!(
            send("GET", &s.at(&path), &[("Authorization", &key)], b"").status,
            200
        );
    }
    assert_refusal(
        &send(
            "GET",
            &s.at(&path),
            &[("Authorization", "Bearer krowk_sk_b02j#another")],
            b"",
        ),
        "too_many_requests",
    );

    // A keyless miss is counted per IP; a poll that finds its mailbox never
    // is, so machines behind one address don't starve each other.
    for _ in 0..2 * limit("keyless_misses_per_minute_per_ip") {
        assert_eq!(mailbox(&s, &slug).status, 200);
    }
    for i in 0..limit("keyless_misses_per_minute_per_ip") {
        assert_refusal(&mailbox(&s, &format!("{i:064x}")), "not_found");
    }
    assert_refusal(
        &mailbox(&s, &format!("{:064x}", 1u64 << 40)),
        "too_many_requests",
    );
    assert_eq!(
        mailbox(&s, &slug).status,
        200,
        "a found mailbox answers past the misses' limit"
    );
    assert_refusal(
        &send(
            "GET",
            &s.at("/v1/browser_blobs/AbCdEfGhIjKlMnOpQrStUv-_0123"),
            &[],
            b"",
        ),
        "not_found",
    );
}

#[test]
fn d11_a_browser_keeps_a_restore_blob_by_its_credential_id() {
    let s = Server::new();
    let (p, other) = (person(&s, "krowk_sk_b02h"), person(&s, "krowk_sk_b02i"));
    let id = "AbCdEfGhIjKlMnOpQrStUv-_0123";
    let path = format!("/v1/browser_blobs/{id}");
    let body = |sealed: &str| json!({"browser_blob": {"sealed": sealed}}).to_string();

    let r = p.browser(&s, "PUT", &path, &body("00ff"));
    assert_shape(&r, "blob_put");
    let r = send("GET", &s.at(&path), &[], b"");
    assert_shape(&r, "blob_get");
    assert_eq!(
        (
            r.json()["browser_blob"]["credential_id"].as_str(),
            r.json()["browser_blob"]["sealed"].as_str()
        ),
        (Some(id), Some("00ff"))
    );

    // The session alone writes too, and replaces it.
    let session = [
        ("Authorization", "Bearer krowk_sk_b02h#browser"),
        ("Content-Type", "application/json"),
    ];
    assert_eq!(
        send("PUT", &s.at(&path), &session, body("0a0b").as_bytes()).status,
        200
    );
    assert_eq!(
        send("GET", &s.at(&path), &[], b"").json()["browser_blob"]["sealed"],
        "0a0b"
    );

    assert_refusal(
        &other.browser(&s, "PUT", &path, &body("00")),
        "credential_taken",
    );
    assert_refusal(
        &signed(
            &s,
            "PUT",
            &path,
            &format!("{}#laptop", p.base),
            &p.machine,
            &body("00"),
        ),
        "not_a_browser",
    );
    let machine_key = [
        ("Authorization", "Bearer krowk_sk_b02h#laptop"),
        ("Content-Type", "application/json"),
    ];
    assert_refusal(
        &send("PUT", &s.at(&path), &machine_key, body("00").as_bytes()),
        "not_a_browser",
    );
    let most = limit("max_sealed_bytes");
    assert_refusal(
        &p.browser(&s, "PUT", &path, &body(&"00".repeat(most + 1))),
        "invalid",
    );
    assert_eq!(
        p.browser(&s, "PUT", &path, &body(&"00".repeat(most)))
            .status,
        200,
        "{most} bytes fit"
    );
    assert_refusal(&p.browser(&s, "PUT", &path, &body("")), "invalid");
    let ids = wire()["limits"]["credential_id_chars"].clone();
    let (shortest, longest) = (
        ids[0].as_u64().unwrap() as usize,
        ids[1].as_u64().unwrap() as usize,
    );
    for bad in [
        "a".repeat(shortest - 1),
        "a".repeat(longest + 1),
        format!("{}=", "a".repeat(shortest)),
    ] {
        let r = p.browser(&s, "PUT", &format!("/v1/browser_blobs/{bad}"), &body("00"));
        assert_refusal(&r, "invalid");
        assert!(
            r.json()["error"]["details"].get("credential_id").is_some(),
            "{}",
            r.text()
        );
    }
    assert_eq!(
        p.browser(
            &s,
            "PUT",
            &format!("/v1/browser_blobs/{}", "a".repeat(longest)),
            &body("00")
        )
        .status,
        200
    );
    assert_refusal(
        &send("PUT", &s.at(&path), &[], body("00").as_bytes()),
        "unauthorized",
    );

    // At most so many a person: a new id past it is refused, a kept one replaced.
    for i in 2..limit("max_blobs_per_person") {
        assert_eq!(
            p.browser(
                &s,
                "PUT",
                &format!("/v1/browser_blobs/{}{i:02}", "b".repeat(shortest)),
                &body("00")
            )
            .status,
            200
        );
    }
    assert_refusal(
        &p.browser(
            &s,
            "PUT",
            &format!("/v1/browser_blobs/{}", "c".repeat(shortest)),
            &body("00"),
        ),
        "too_many_blobs",
    );
    assert_eq!(p.browser(&s, "PUT", &path, &body("0c")).status, 200);

    assert_refusal(&other.browser(&s, "DELETE", &path, ""), "not_found");
    assert_shape(&p.browser(&s, "DELETE", &path, ""), "blob_delete");
    assert_refusal(&send("GET", &s.at(&path), &[], b""), "not_found");

    // A keyless miss is counted per IP, apart from the mailbox's.
    let s = Server::new();
    for _ in 0..limit("keyless_misses_per_minute_per_ip") {
        assert_eq!(send("GET", &s.at(&path), &[], b"").status, 404);
    }
    assert_refusal(&send("GET", &s.at(&path), &[], b""), "too_many_requests");
}

/// One of the new machine's keyless steps through its mailbox.
fn mailbox_step(s: &Server, slug: &str, step: &str, field: &str, hex: &str) -> Response {
    let body = json!({"pairing": {field: hex}}).to_string();
    send(
        "PUT",
        &s.at(&format!("/v1/pairing_mailboxes/{slug}/{step}")),
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
}

/// B04 (D7 step 5): a machine of the claimer opens today's pairing for the
/// request, and the new machine, keyless, reads it in its mailbox and steps
/// it by its slug alone; no key finds it or steps its joiner's side.
#[test]
fn d7_a_claimers_machine_opens_the_pairing_and_b_steps_it_by_its_mailbox() {
    let s = Server::new();
    let (p, other) = (person(&s, "krowk_sk_b04a"), person(&s, "krowk_sk_b04b"));
    let user = p.machine_client(&s).user_id().unwrap();
    let pairing = format!("/v1/users/{user}/pairing");
    let open_for = |p: &Person, route: &str| {
        let user = p.machine_client(&s).user_id().unwrap();
        p.machine_with(
            &s,
            "POST",
            &format!("/v1/users/{user}/pairing"),
            &json!({"pairing": {"link": route}}).to_string(),
        )
    };
    // B03: only the machine whose claim the request keeps opens.
    let machine_claims = |p: &Person, route: &str| {
        let me = p.machine.device.id().to_string();
        let claim = json!({ "machine_claim": { "machine": me, "act": "a".repeat(64), "signature": "c".repeat(128) } }).to_string();
        assert_eq!(
            p.machine_with(
                &s,
                "POST",
                &format!("/v1/pairing_links/{route}/machine_claim"),
                &claim
            )
            .status,
            200
        );
    };
    let (route, slug, _) = open(&s);

    // Unclaimed, or claimed by another person: no such request to open for.
    assert_refusal(&open_for(&p, &route), "not_found");
    assert_eq!(
        p.browser(&s, "POST", &format!("/v1/pairing_links/{route}/claim"), "")
            .status,
        200
    );
    assert_refusal(&open_for(&other, &route), "not_found");
    let r = p.machine_with(&s, "POST", &pairing, r#"{"pairing": {"link": "nope"}}"#);
    assert_refusal(&r, "invalid");
    assert!(
        r.json()["error"]["details"].get("link").is_some(),
        "{}",
        r.text()
    );
    assert_refusal(
        &send(
            "POST",
            &s.at(&pairing),
            &[("Content-Type", "application/json")],
            br#"{"pairing": {"link": "7k2m9x4hq3n8d"}}"#,
        ),
        "unauthorized",
    );

    // Before the open, the mailbox has no pairing, and a step finds none.
    assert!(
        mailbox(&s, &slug).json()["pairing_mailbox"]
            .get("pairing")
            .is_none()
    );
    assert_refusal(
        &mailbox_step(&s, &slug, "join", "joiner_message", "00"),
        "not_found",
    );

    // Claimed, and no machine's claim kept yet: not this machine's to open.
    assert_refusal(&open_for(&p, &route), "not_found");
    machine_claims(&p, &route);
    let r = open_for(&p, &route);
    assert_shape(&r, "pairing_open_link");
    let id = r.json()["id"].as_str().unwrap().to_owned();
    assert_refusal(&open_for(&p, &route), "pairing_session_taken");
    // It is the person's one live pairing, as today's are.
    let (second, second_slug, _) = open(&s);
    assert_eq!(
        p.browser(&s, "POST", &format!("/v1/pairing_links/{second}/claim"), "")
            .status,
        200
    );
    machine_claims(&p, &second);
    assert_refusal(&open_for(&p, &second), "pairing_open");

    let r = mailbox(&s, &slug);
    assert_shape(&r, "mailbox_paired");
    let read = &r.json()["pairing_mailbox"]["pairing"];
    assert_eq!(
        (read["id"].as_str(), read["user_id"].as_str()),
        (Some(id.as_str()), Some(user.as_str()))
    );

    // No key finds it, nor joins it: the mailbox alone.
    assert_ne!(p.machine(&s, "GET", &format!("{pairing}/find")).status, 200);
    assert_refusal(
        &p.machine_with(
            &s,
            "PUT",
            &format!("{pairing}/join"),
            r#"{"pairing": {"joiner_message": "00"}}"#,
        ),
        "not_found",
    );

    // Its caps, then its steps in turn.
    let most = limit("max_joiner_message_bytes");
    assert_refusal(
        &mailbox_step(&s, &slug, "join", "joiner_message", &"00".repeat(most + 1)),
        "invalid",
    );
    let r = mailbox_step(&s, &slug, "join", "joiner_message", &"00".repeat(most));
    assert_shape(&r, "mailbox_step");
    assert_eq!(r.json()["joiner_message"], "00".repeat(most));
    // Out of turn (confirmation before A's answer) ends it, and it is gone.
    assert_refusal(
        &mailbox_step(&s, &slug, "confirmation", "joiner_confirmation", "00"),
        "pairing_out_of_turn",
    );
    assert_refusal(
        &mailbox_step(&s, &slug, "acknowledgement", "joiner_ack", "00"),
        "pairing_gone",
    );
    assert_refusal(
        &send(
            "DELETE",
            &s.at(&format!("/v1/pairing_mailboxes/{slug}/pairing")),
            &[],
            b"",
        ),
        "pairing_gone",
    );
    // One pairing a request, ever.
    assert_refusal(&open_for(&p, &route), "pairing_session_taken");

    // B ends one: 204, then gone. A pairing opened for a request is held to
    // the claim's ten minutes.
    let (route, slug) = (second, second_slug);
    assert_eq!(open_for(&p, &route).status, 201);
    assert_shape(
        &send(
            "DELETE",
            &s.at(&format!("/v1/pairing_mailboxes/{slug}/pairing")),
            &[],
            b"",
        ),
        "mailbox_end",
    );
    assert_refusal(
        &send(
            "DELETE",
            &s.at(&format!("/v1/pairing_mailboxes/{slug}/pairing")),
            &[],
            b"",
        ),
        "pairing_gone",
    );
    let (route, _, _) = open(&s);
    assert_eq!(
        p.browser(&s, "POST", &format!("/v1/pairing_links/{route}/claim"), "")
            .status,
        200
    );
    machine_claims(&p, &route);
    s.advance(secs(limit("lifetime_seconds")));
    assert_refusal(&open_for(&p, &route), "not_found");

    // A slug that names no request is a miss, counted as the poll's.
    let s = Server::new();
    let nope = "0".repeat(64);
    for _ in 0..limit("keyless_misses_per_minute_per_ip") {
        assert_eq!(
            mailbox_step(&s, &nope, "join", "joiner_message", "00").status,
            404
        );
    }
    assert_refusal(
        &mailbox_step(&s, &nope, "join", "joiner_message", "00"),
        "too_many_requests",
    );
    assert_refusal(
        &send(
            "DELETE",
            &s.at(&format!("/v1/pairing_mailboxes/{nope}/pairing")),
            &[],
            b"",
        ),
        "too_many_requests",
    );
}
