//! The central state store against the stand-in registry (R-CST-1,
//! R-CST-2, R-CST-5): records written by compare-and-swap on their
//! version, answers written once, tombstones, the id key as a person
//! record, and the one feed — the snapshot, then only changes, an empty
//! poll held and woken by a write. The stand-in keeps D9's envelope and
//! the bytes, nothing else (`GET /_state_store`, stand-in only).

use gruntas_api::Client;
use gruntas_api::state::{self, Hint, Kind, Put};
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::user_key::UserKey;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_state";
const T0: u64 = 1_790_000_000;

struct Machine {
    device: DeviceKey,
    signing: [u8; 32],
    key: String,
}

impl Machine {
    fn new(name: &str) -> Machine {
        Machine {
            device: DeviceKey::generate(),
            signing: *SigningKey::generate().secret_bytes(),
            key: format!("{TOKEN}#{name}"),
        }
    }

    fn id(&self) -> String {
        self.device.id().to_string()
    }

    fn signing(&self) -> SigningKey {
        SigningKey::from_secret(&self.signing).unwrap()
    }

    fn subject(&self, name: &str) -> Subject {
        Subject {
            kind: DeviceKind::Device,
            name: name.into(),
            os: "linux".into(),
            device: self.device.public(),
            signing: self.signing().public(),
        }
    }

    fn client(&self, url: &str) -> Client {
        Client::new(url, &self.key)
            .signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
    }
}

/// The stand-in, the host that started the person's device list and the
/// phone it added, each key bound to its device.
struct Person {
    _registry: gruntas_devregistry::Running,
    addr: std::net::SocketAddr,
    url: String,
    host: Machine,
    phone: Machine,
    chain: Chain,
    user: UserKey,
}

fn person() -> Person {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let url = format!("{}/v1", registry.url());
    let (host, phone) = (Machine::new("host"), Machine::new("phone"));
    let (chain, start) = Chain::start(host.subject("host"), &host.signing(), None, T0).unwrap();
    let user = start.newest;
    let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
        b.iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect()
    };
    let init = ListPost {
        entries: entries(&start.entries),
        links: Vec::new(),
        wraps: vec![(
            host.id(),
            hex(&user.wrap_to(&host.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).init_device_list(&init).unwrap();
    let (chain, added) = chain
        .batch(
            &user,
            vec![Change::Add(phone.subject("phone"))],
            host.device.id(),
            &host.signing(),
            T0 + 1,
        )
        .unwrap();
    let append = ListPost {
        entries: entries(&added.entries),
        links: Vec::new(),
        wraps: vec![(
            phone.id(),
            hex(&user.wrap_to(&phone.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).append_device_list(&append).unwrap();
    phone.client(&url).claim_key_device().unwrap();
    Person {
        addr: registry.addr(),
        _registry: registry,
        url,
        host,
        phone,
        chain,
        user: added.newest,
    }
}

fn raw(addr: std::net::SocketAddr, request: &str) -> String {
    let mut conn = std::net::TcpStream::connect(addr).unwrap();
    conn.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    conn.read_to_string(&mut answer).unwrap();
    answer
}

fn stored(addr: std::net::SocketAddr) -> Value {
    let answer = raw(
        addr,
        "GET /_state_store HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    );
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    serde_json::from_str(&answer[answer.find("\r\n\r\n").unwrap() + 4..]).unwrap()
}

/// An HMAC id, as the client would make one: 32 bytes, hex.
fn id(n: u8) -> String {
    hex(&[n; 32])
}

fn put<'a>(id: &'a str, kind: Kind, version: u64, replaces: u64, sealed: &'a [u8]) -> Put<'a> {
    Put {
        id,
        kind,
        version,
        replaces,
        hint: Hint::None,
        sealed,
    }
}

/// R-CST-1: a write names the version it replaces and is refused with 409
/// unless that is the stored one, the stored one named; an id keeps its
/// kind.
#[test]
fn r_cst_1_a_stale_version_is_refused_with_409() {
    let p = person();
    let host = p.host.client(&p.url);
    let list = id(1);
    let first = host
        .put_state_record(&put(&list, Kind::List, 1, 0, b"v1"))
        .unwrap();
    assert_eq!(
        (first.kind, first.version, first.device.as_str(), first.seq),
        (Kind::List, 1, p.host.id().as_str(), 2)
    );
    assert!(first.sealed.is_empty(), "a write's answer carries no bytes");

    // The phone read version 1 too, and loses the race to the host.
    host.put_state_record(&put(&list, Kind::List, 2, 1, b"host v2"))
        .unwrap();
    let e = p
        .phone
        .client(&p.url)
        .put_state_record(&put(&list, Kind::List, 2, 1, b"phone v2"))
        .unwrap_err();
    assert_eq!(
        (e.code().as_str(), e.status, state::conflict_version(&e)),
        (state::CONFLICT, 409, Some(2)),
        "{e:?}"
    );
    // A create of an id that exists conflicts too: the loser joins it (D4).
    let e = host
        .put_state_record(&put(&list, Kind::List, 1, 0, b"again"))
        .unwrap_err();
    assert_eq!(state::conflict_version(&e), Some(2));
    p.phone
        .client(&p.url)
        .put_state_record(&put(&list, Kind::List, 3, 2, b"phone v3"))
        .unwrap();

    let e = host
        .put_state_record(&put(&list, Kind::Session, 4, 3, b"x"))
        .unwrap_err();
    assert_eq!(
        (e.code().as_str(), e.status),
        (state::KIND_MISMATCH, 409),
        "{e:?}"
    );
    let e = host
        .put_state_record(&put(&list, Kind::List, 3, 3, b"x"))
        .unwrap_err();
    assert_eq!(
        e.status, 422,
        "a version must be above the one it replaces: {e:?}"
    );
}

/// R-CST-1, D11: an answer intent, and a retraction, is written once — a
/// second put of its id is refused whatever version it names, and so is
/// one after its tombstone.
#[test]
fn r_cst_1_an_answer_id_is_written_once() {
    let p = person();
    let phone = p.phone.client(&p.url);
    let (answer, retraction) = (id(2), id(3));
    phone
        .put_state_record(&put(&answer, Kind::Answer, 1, 0, b"intent"))
        .unwrap();
    for (version, replaces) in [(1, 0), (2, 1)] {
        let e = phone
            .put_state_record(&put(&answer, Kind::Answer, version, replaces, b"another"))
            .unwrap_err();
        assert_eq!(
            (e.code().as_str(), e.status),
            (state::WRITTEN, 409),
            "{e:?}"
        );
    }
    phone
        .put_state_record(&put(&retraction, Kind::Retraction, 1, 0, b"retract"))
        .unwrap();
    let e = phone
        .put_state_record(&put(&retraction, Kind::Retraction, 2, 1, b"again"))
        .unwrap_err();
    assert_eq!(e.code(), state::WRITTEN);

    // Tombstoned when its decision closes, and still not written again.
    p.host
        .client(&p.url)
        .remove_state_record(&answer, 1)
        .unwrap();
    let e = phone
        .put_state_record(&put(&answer, Kind::Answer, 2, 1, b"after"))
        .unwrap_err();
    assert_eq!(e.code(), state::WRITTEN);
}

/// R-ONB-32, OC02's vector (gruntas/cloud `state_store_test.rb`): a
/// machine_added is written once per device id, by any of the person's
/// devices, never removed, and served in the feed.
#[test]
fn r_onb_32_a_machine_added_is_written_once_and_never_removed() {
    let p = person();
    let (host, phone) = (p.host.client(&p.url), p.phone.client(&p.url));
    let (one, other) = ("ab".repeat(32), id(7));
    let sealed = gruntas_client::e2e::unhex("00112233445566778899aabbccddeeff").unwrap();
    let first = host
        .put_state_record(&put(&one, Kind::MachineAdded, 1, 0, &sealed))
        .unwrap();
    assert_eq!(
        (first.kind, first.version, first.device.as_str(), first.hint),
        (Kind::MachineAdded, 1, p.host.id().as_str(), Hint::None)
    );
    for (version, replaces) in [(2, 1), (1, 0)] {
        let e = phone
            .put_state_record(&put(&one, Kind::MachineAdded, version, replaces, b"again"))
            .unwrap_err();
        assert_eq!(
            (e.code().as_str(), e.status),
            (state::WRITTEN, 409),
            "{e:?}"
        );
    }
    let e = host.remove_state_record(&one, 1).unwrap_err();
    assert_eq!(
        (e.code().as_str(), e.status),
        (state::WRITTEN, 409),
        "{e:?}"
    );
    phone
        .put_state_record(&put(&other, Kind::MachineAdded, 1, 0, b"other"))
        .unwrap();
    let feed = phone.state_feed(0, Duration::ZERO).unwrap();
    let mut ids: Vec<&str> = feed
        .records
        .iter()
        .filter(|r| r.kind == Kind::MachineAdded)
        .map(|r| r.id.as_str())
        .collect();
    ids.sort();
    assert_eq!(ids, [other.as_str(), one.as_str()]);
    assert_eq!(
        feed.records.iter().find(|r| r.id == one).unwrap().sealed,
        sealed
    );
}

/// Tombstones: a removal names the live version, else 409, and leaves a
/// tombstone one version above it, so a writer still naming the removed
/// version conflicts instead of undoing the removal; a tombstoned list's
/// id is written again over the tombstone's version.
#[test]
fn r_cst_1_a_removal_names_the_live_version_and_leaves_a_tombstone() {
    let p = person();
    let host = p.host.client(&p.url);
    let list = id(4);
    host.put_state_record(&put(&list, Kind::List, 1, 0, b"v1"))
        .unwrap();
    host.put_state_record(&put(&list, Kind::List, 2, 1, b"v2"))
        .unwrap();
    assert_eq!(
        state::conflict_version(&host.remove_state_record(&list, 1).unwrap_err()),
        Some(2)
    );
    let gone = host.remove_state_record(&list, 2).unwrap();
    assert_eq!((gone.kind, gone.version), (Kind::List, 3));
    assert_eq!(
        host.remove_state_record(&list, 2).unwrap_err().code(),
        "no_record"
    );
    assert_eq!(
        host.remove_state_record(&id(9), 1).unwrap_err().code(),
        "no_record"
    );
    let stale = p
        .phone
        .client(&p.url)
        .put_state_record(&put(&list, Kind::List, 3, 2, b"stale"))
        .unwrap_err();
    assert_eq!(
        state::conflict_version(&stale),
        Some(3),
        "a write that has not seen the removal: {stale:?}"
    );
    host.put_state_record(&put(&list, Kind::List, 4, 3, b"anew"))
        .unwrap();
}

/// R-CST-5: since=0 is the snapshot of live records with their bytes;
/// the cursor it returns gives only what changed and was removed after it,
/// and the next cursor.
#[test]
fn r_cst_5_the_feed_returns_the_snapshot_then_only_changes() {
    let p = person();
    let (host, phone) = (p.host.client(&p.url), p.phone.client(&p.url));
    let (session, list, gone) = (id(5), id(6), id(7));
    host.put_state_record(&Put {
        hint: Hint::Finished,
        ..put(&session, Kind::Session, 1, 0, b"session")
    })
    .unwrap();
    host.put_state_record(&put(&list, Kind::List, 1, 0, b"list"))
        .unwrap();
    host.put_state_record(&put(&gone, Kind::Head, 1, 0, b"head"))
        .unwrap();
    host.remove_state_record(&gone, 1).unwrap();

    let snapshot = phone.state_feed(0, Duration::ZERO).unwrap();
    let ids: Vec<&str> = snapshot.records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        [session.as_str(), list.as_str()],
        "live records in sequence order, no tombstone"
    );
    assert!(snapshot.removed.is_empty() && !snapshot.more);
    assert_eq!(snapshot.next, 5);
    let s = &snapshot.records[0];
    assert_eq!(
        (
            s.kind,
            s.version,
            s.device.as_str(),
            s.hint,
            s.sealed.as_slice()
        ),
        (
            Kind::Session,
            1,
            p.host.id().as_str(),
            Hint::Finished,
            b"session".as_slice()
        )
    );

    host.put_state_record(&Put {
        hint: Hint::NeedsYou,
        ..put(&list, Kind::List, 2, 1, b"list v2")
    })
    .unwrap();
    host.remove_state_record(&session, 1).unwrap();
    let changes = phone.state_feed(snapshot.next, Duration::ZERO).unwrap();
    assert_eq!(
        changes
            .records
            .iter()
            .map(|r| (r.id.as_str(), r.version, r.hint, r.sealed.as_slice()))
            .collect::<Vec<_>>(),
        [(list.as_str(), 2, Hint::NeedsYou, b"list v2".as_slice())]
    );
    assert_eq!(
        changes
            .removed
            .iter()
            .map(|r| (r.id.as_str(), r.kind, r.sealed.is_empty()))
            .collect::<Vec<_>>(),
        [(session.as_str(), Kind::Session, true)]
    );
    assert_eq!(changes.next, 7);

    let nothing = phone.state_feed(changes.next, Duration::ZERO).unwrap();
    assert_eq!(
        (nothing.records.len(), nothing.removed.len(), nothing.next),
        (0, 0, 7)
    );
    let e = phone.state_feed(99, Duration::ZERO).unwrap_err();
    assert_eq!(
        e.status, 422,
        "a cursor past the feed starts again from 0: {e:?}"
    );
}

/// R-CST-5: an empty store's snapshot gives a cursor whose poll is held,
/// not another snapshot, and the first write wakes it.
#[test]
fn r_cst_5_an_empty_stores_next_poll_is_held() {
    let p = person();
    let empty = p
        .phone
        .client(&p.url)
        .state_feed(0, Duration::ZERO)
        .unwrap();
    assert_eq!((empty.records.len(), empty.next), (0, 1));
    let at = Instant::now();
    assert_eq!(
        p.phone
            .client(&p.url)
            .state_feed(empty.next, Duration::from_millis(600))
            .unwrap()
            .next,
        1
    );
    assert!(
        at.elapsed() >= Duration::from_millis(950),
        "a wait under a second rounds up: {:?}",
        at.elapsed()
    );
    p.host
        .client(&p.url)
        .put_state_record(&put(&id(60), Kind::Head, 1, 0, b"h"))
        .unwrap();
    let first = p
        .phone
        .client(&p.url)
        .state_feed(empty.next, Duration::ZERO)
        .unwrap();
    assert_eq!((first.records.len(), first.next), (1, 2));
}

/// R-CST-5: a snapshot bigger than a page comes in pages, `more` set on
/// each but the last, every record once.
#[test]
fn r_cst_5_a_large_snapshot_comes_in_pages() {
    let p = person();
    let host = p.host.client(&p.url);
    let big = vec![7u8; state::MAX_SEALED];
    let ids: Vec<String> = (10..16).map(id).collect();
    for i in &ids {
        host.put_state_record(&put(i, Kind::List, 1, 0, &big))
            .unwrap();
    }
    let (mut seen, mut since, mut pages) = (Vec::new(), 0, 0);
    loop {
        let page = host.state_feed(since, Duration::ZERO).unwrap();
        pages += 1;
        seen.extend(page.records.into_iter().map(|r| r.id));
        since = page.next;
        if !page.more {
            break;
        }
    }
    assert_eq!(seen, ids);
    assert!(pages > 1, "{pages}");
    assert_eq!(since, 7);
}

/// R-CST-5: with nothing after the cursor the poll is held for its wait,
/// then answers empty with the same cursor; a write wakes a held poll at
/// once.
#[test]
fn r_cst_5_an_empty_poll_is_held_and_woken_by_a_write() {
    let p = person();
    let host = p.host.client(&p.url);
    host.put_state_record(&put(&id(20), Kind::Session, 1, 0, b"s"))
        .unwrap();
    let since = host.state_feed(0, Duration::ZERO).unwrap().next;

    let at = Instant::now();
    let held = host.state_feed(since, Duration::from_secs(1)).unwrap();
    assert!(
        at.elapsed() >= Duration::from_millis(950),
        "{:?}",
        at.elapsed()
    );
    assert_eq!((held.records.len(), held.next), (0, since));

    let reader = p.phone.client(&p.url);
    let at = Instant::now();
    let waiting =
        std::thread::spawn(move || reader.state_feed(since, state::LONGEST_WAIT).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    host.put_state_record(&put(&id(21), Kind::Session, 1, 0, b"woke"))
        .unwrap();
    let woke = waiting.join().unwrap();
    assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
    assert_eq!(
        woke.records
            .iter()
            .map(|r| r.sealed.as_slice())
            .collect::<Vec<_>>(),
        [b"woke".as_slice()]
    );
    assert_eq!(woke.next, since + 1);
}

/// R-CST-2: the stand-in keeps D9's envelope and the bytes as sent, and
/// nothing else (`GET /_state_store` names every field it keeps, by
/// destructuring, so one added there shows here).
#[test]
fn r_cst_2_nothing_beyond_the_envelope_is_stored() {
    let p = person();
    let host = p.host.client(&p.url);
    let list = id(30);
    host.put_state_record(&Put {
        hint: Hint::NeedsYou,
        ..put(&list, Kind::List, 1, 0, b"sealed list")
    })
    .unwrap();
    host.put_state_record(&put(&id(31), Kind::Session, 1, 0, b"s"))
        .unwrap();
    host.put_state_record(&put(&id(32), Kind::Head, 1, 0, b"h"))
        .unwrap();
    host.remove_state_record(&id(32), 1).unwrap();

    let held = stored(p.addr);
    let rows = held["records"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        let mut fields: Vec<&String> = row.as_object().unwrap().keys().collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "device",
                "hint",
                "id",
                "kind",
                "removed",
                "sealed",
                "seq",
                "updated_at",
                "version"
            ],
            "D9's envelope and the bytes, nothing else"
        );
    }
    assert_eq!(
        rows[0]["sealed"],
        json!(hex(b"sealed list")),
        "the bytes as sent"
    );
    assert_eq!(
        (
            rows[0]["kind"].as_str(),
            rows[0]["hint"].as_str(),
            rows[0]["device"].as_str()
        ),
        (Some("list"), Some("needs_you"), Some(p.host.id().as_str()))
    );
    assert_eq!(
        (rows[2]["sealed"].as_str(), rows[2]["removed"].as_bool()),
        (Some(""), Some(true)),
        "a tombstone keeps no bytes"
    );
}

/// D6: the id key is a person record minted with a write that expects
/// none; the second mint conflicts and adopts the first.
#[test]
fn d6_the_id_key_is_minted_once_as_a_person_record() {
    let p = person();
    p.host
        .client(&p.url)
        .put_person_record(state::ID_KEY, b"wrapped id key", 1, 0)
        .unwrap();
    let e = p
        .phone
        .client(&p.url)
        .put_person_record(state::ID_KEY, b"another", 1, 0)
        .unwrap_err();
    assert_eq!(e.code(), "record_conflict");
    let got = p
        .phone
        .client(&p.url)
        .person_record(state::ID_KEY, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (got.sealed.as_slice(), got.device.as_str()),
        (b"wrapped id key".as_slice(), p.host.id().as_str())
    );
}

/// Over 256 KiB sealed, an id that is not an HMAC, a hint there is not, or
/// no device signature: refused.
#[test]
fn r_cst_1_a_write_is_within_its_size_and_shape() {
    let p = person();
    let host = p.host.client(&p.url);
    let e = host
        .put_state_record(&put(
            &id(40),
            Kind::List,
            1,
            0,
            &vec![0u8; state::MAX_SEALED + 1],
        ))
        .unwrap_err();
    assert_eq!(
        (e.code().as_str(), e.status),
        ("record_too_large", 413),
        "{e:?}"
    );
    host.put_state_record(&put(
        &id(40),
        Kind::List,
        1,
        0,
        &vec![0u8; state::MAX_SEALED],
    ))
    .unwrap();
    assert_eq!(
        host.put_state_record(&put("abcd", Kind::List, 1, 0, b"x"))
            .unwrap_err()
            .status,
        422
    );
    assert_eq!(
        host.put_state_record(&Put {
            hint: Hint::Unknown,
            ..put(&id(41), Kind::List, 1, 0, b"x")
        })
        .unwrap_err()
        .status,
        422
    );
    assert_eq!(
        host.put_state_record(&put(&id(41), Kind::Unknown, 1, 0, b"x"))
            .unwrap_err()
            .status,
        422
    );
    assert_eq!(
        Client::new(&p.url, &p.host.key)
            .state_feed(0, Duration::ZERO)
            .unwrap_err()
            .code(),
        "device_signature_missing"
    );
}

fn revoke(p: &Person, device: &str) {
    let request = format!(
        "POST /_settings/devices/{device}/revocation HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        p.host.key
    );
    let answer = raw(p.addr, &request);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
}

/// A revoked device is refused every call, as for person records.
#[test]
fn r_cst_1_a_revoked_device_is_refused() {
    let p = person();
    let phone = p.phone.client(&p.url);
    phone.state_feed(0, Duration::ZERO).unwrap();
    p.host
        .client(&p.url)
        .put_state_record(&put(&id(50), Kind::List, 1, 0, b"x"))
        .unwrap();
    revoke(&p, &p.phone.id());
    // Its own key is revoked with it; another key it signs with is refused
    // for the device.
    let other = Client::new(&p.url, &format!("{TOKEN}#spare"))
        .signed_by(DeviceSigner::new(p.phone.device.id(), p.phone.signing()).shared());
    for c in [&phone, &other] {
        assert!(matches!(
            c.put_state_record(&put(&id(51), Kind::List, 1, 0, b"x"))
                .unwrap_err()
                .status,
            401 | 403
        ));
        assert!(matches!(
            c.state_feed(0, Duration::ZERO).unwrap_err().status,
            401 | 403
        ));
        assert!(matches!(
            c.remove_state_record(&id(50), 1).unwrap_err().status,
            401 | 403
        ));
    }
    let held = stored(p.addr);
    assert_eq!(
        (
            held["records"].as_array().unwrap().len(),
            held["records"][0]["removed"].as_bool()
        ),
        (1, Some(false)),
        "nothing written or removed"
    );
}

/// A poll held when its device is revoked is woken and refused, so the
/// device sees nothing written after.
#[test]
fn r_cst_1_a_held_poll_of_a_revoked_device_is_refused() {
    let p = person();
    let phone = p.phone.client(&p.url);
    let since = phone.state_feed(0, Duration::ZERO).unwrap().next;
    let waiting = std::thread::spawn(move || phone.state_feed(since, state::LONGEST_WAIT));
    std::thread::sleep(Duration::from_millis(300));
    revoke(&p, &p.phone.id());
    p.host
        .client(&p.url)
        .put_state_record(&put(&id(53), Kind::List, 1, 0, b"after"))
        .unwrap();
    let e = waiting.join().unwrap().unwrap_err();
    assert_eq!(
        (e.status, e.code().as_str()),
        (403, "device_revoked"),
        "{e:?}"
    );
}

/// A device the chain removed is refused every call, as for person records.
#[test]
fn r_cst_1_a_removed_device_is_refused() {
    let p = person();
    let (_, removed) = p
        .chain
        .batch(
            &p.user,
            vec![Change::Remove(p.phone.subject("phone"))],
            p.host.device.id(),
            &p.host.signing(),
            T0 + 2,
        )
        .unwrap();
    let post = ListPost {
        entries: removed
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect(),
        links: removed.links.iter().map(|l| hex(l)).collect(),
        wraps: removed
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), hex(w)))
            .collect(),
        start_over: false,
    };
    p.host.client(&p.url).append_device_list(&post).unwrap();
    let phone = p.phone.client(&p.url);
    p.host
        .client(&p.url)
        .put_state_record(&put(&id(52), Kind::List, 1, 0, b"x"))
        .unwrap();
    assert!(matches!(
        phone
            .put_state_record(&put(&id(51), Kind::List, 1, 0, b"x"))
            .unwrap_err()
            .status,
        401 | 403
    ));
    assert!(matches!(
        phone.state_feed(0, Duration::ZERO).unwrap_err().status,
        401 | 403
    ));
    assert!(matches!(
        phone.remove_state_record(&id(52), 1).unwrap_err().status,
        401 | 403
    ));
    assert_eq!(
        p.host
            .client(&p.url)
            .state_feed(0, Duration::ZERO)
            .unwrap()
            .records
            .len(),
        1
    );
}

const COMMAND: &str = "0190f3c2-0000-7000-8000-00000000c518";
const DROPPED: &str = "0190f3c2-0000-7000-8000-00000000c519";

/// R-CST-18 (D20): a host command sent the device that holds the feed's
/// long-poll wakes it at once, as the command it is delivered in a presence
/// refresh; another device's feed does not carry it.
#[test]
fn r_cst_18_a_held_poll_is_delivered_a_command_at_once() {
    let p = person();
    let host = p.host.client(&p.url);
    host.put_state_record(&put(&id(40), Kind::Session, 1, 0, b"s"))
        .unwrap();
    let since = host.state_feed(0, Duration::ZERO).unwrap().next;
    let at = Instant::now();
    let waiting = std::thread::spawn(move || host.state_feed(since, state::LONGEST_WAIT).unwrap());
    std::thread::sleep(Duration::from_millis(300));
    let phone = p.phone.client(&p.url);
    phone
        .send_host_command(&p.host.id(), COMMAND, b"sealed to the host")
        .unwrap();
    let woke = waiting.join().unwrap();
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    let got: Vec<(&str, &str, &[u8])> = woke
        .commands
        .iter()
        .map(|c| (c.id.as_str(), c.from.as_str(), c.sealed.as_slice()))
        .collect();
    assert_eq!(
        got,
        [(
            COMMAND,
            p.phone.id().as_str(),
            b"sealed to the host".as_slice()
        )]
    );
    assert!(woke.records.is_empty() && woke.next > since);
    assert_eq!(
        phone.state_feed(0, Duration::ZERO).unwrap().commands,
        vec![],
        "the sender's feed carries none"
    );
}

/// D20: a poll that dropped loses no command — asked again from the same
/// cursor, or from 0, it is there until answered; past it, and once
/// answered, it is not.
#[test]
fn d20_a_poll_asked_again_loses_no_command_and_an_answered_one_is_gone() {
    let p = person();
    let host = p.host.client(&p.url);
    let since = host.state_feed(0, Duration::ZERO).unwrap().next;
    p.phone
        .client(&p.url)
        .send_host_command(&p.host.id(), DROPPED, b"x")
        .unwrap();
    let ids = |f: &state::Feed| f.commands.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    let again = host.state_feed(since, Duration::ZERO).unwrap();
    assert_eq!(ids(&again), [DROPPED]);
    assert_eq!(
        ids(&host.state_feed(since, Duration::ZERO).unwrap()),
        [DROPPED],
        "the same cursor again"
    );
    assert_eq!(
        ids(&host.state_feed(0, Duration::ZERO).unwrap()),
        [DROPPED],
        "every one waiting, from 0"
    );
    assert_eq!(
        ids(&host.state_feed(again.next, Duration::ZERO).unwrap()),
        Vec::<String>::new()
    );
    host.answer_host_command(DROPPED, b"answered").unwrap();
    assert_eq!(
        ids(&host.state_feed(since, Duration::ZERO).unwrap()),
        Vec::<String>::new()
    );
    assert_eq!(
        ids(&host.state_feed(0, Duration::ZERO).unwrap()),
        Vec::<String>::new()
    );
}
