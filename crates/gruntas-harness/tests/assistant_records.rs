//! The assistant's records against the stand-in registry (AS03, the
//! assistant's spec, D3): the person-scoped record endpoints as
//! gruntas/cloud's registry has them (AS02), reached through
//! `records::Registry`, and two devices keeping the records through it.

use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::assistant::{
    AssistantRecord, Fetched, MAX_SEALED, PutError, RecordKind, RecordStore,
};
use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::user_key::UserKeys;
use gruntas_harness::sync::records::{Keeper, Reader, Registry};
use std::net::TcpListener;

const T0: u64 = 1_790_000_000;

struct Machine {
    device: DeviceKey,
    signing: SigningKey,
    key: String,
}

impl Machine {
    fn new(name: &str) -> Machine {
        Machine {
            device: DeviceKey::generate(),
            signing: SigningKey::generate(),
            key: format!("krowk_sk_records#{name}"),
        }
    }

    fn subject(&self, name: &str) -> Subject {
        Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: self.device.public(),
            signing: self.signing.public(),
        }
    }

    fn client(&self, url: &str) -> Client {
        let signing = SigningKey::from_secret(&*self.signing.secret_bytes()).unwrap();
        Client::new(url, &self.key).signed_by(DeviceSigner::new(self.device.id(), signing).shared())
    }
}

/// The stand-in, and a host and a phone on the person's list.
struct Person {
    _registry: gruntas_devregistry::Running,
    host: (Machine, Client),
    phone: (Machine, Client),
    chain: Chain,
    keys: UserKeys,
    id: String,
}

fn person() -> Person {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let url = format!("{}/v1", registry.url());
    let (host, phone) = (Machine::new("host"), Machine::new("phone"));
    let (chain, start) = Chain::start(host.subject("host"), &host.signing, None, T0).unwrap();
    let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
        b.iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect()
    };
    let init = ListPost {
        entries: entries(&start.entries),
        links: Vec::new(),
        wraps: vec![(
            host.device.id().to_string(),
            hex(&start.newest.wrap_to(&host.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).init_device_list(&init).unwrap();
    let (chain, added) = chain
        .batch(
            &start.newest,
            vec![Change::Add(phone.subject("phone"))],
            host.device.id(),
            &host.signing,
            T0 + 1,
        )
        .unwrap();
    let append = ListPost {
        entries: entries(&added.entries),
        links: Vec::new(),
        wraps: vec![(
            phone.device.id().to_string(),
            hex(&added.newest.wrap_to(&phone.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).append_device_list(&append).unwrap();
    phone.client(&url).claim_key_device().unwrap();
    let (hc, pc) = (host.client(&url), phone.client(&url));
    let id = hc.user_id().unwrap();
    Person {
        _registry: registry,
        host: (host, hc),
        phone: (phone, pc),
        chain,
        keys: UserKeys::new(added.newest, []).unwrap(),
        id,
    }
}

#[test]
fn as03_the_stand_in_keeps_a_persons_records_as_the_registry_does() {
    let p = person();
    let (host, phone) = (Registry(&p.host.1), Registry(&p.phone.1));
    assert_eq!(
        host.get(RecordKind::Assistant, 0),
        Ok(Fetched::Absent),
        "no record yet: 404 no_record"
    );
    let stored = host
        .put(RecordKind::Assistant, b"sealed one", 1, 0)
        .unwrap();
    assert_eq!(
        (stored.revision, stored.device),
        (1, Some(p.host.0.device.id().to_string()))
    );
    // Written against a revision that moved on: 409, the stored one named.
    assert_eq!(
        phone.put(RecordKind::Assistant, b"sealed two", 1, 0),
        Err(PutError::Conflict { stored: 1 })
    );
    assert_eq!(
        phone.put(RecordKind::Notebook, b"sealed two", 5, 3),
        Err(PutError::Conflict { stored: 0 }),
        "kinds are apart"
    );
    let Err(PutError::Refused(r)) = phone.put(RecordKind::Assistant, b"sealed two", 1, 1) else {
        panic!("a revision not above the one it replaces")
    };
    assert_eq!(r.code, "invalid");
    let Err(PutError::Refused(r)) =
        phone.put(RecordKind::Assistant, &vec![7; MAX_SEALED + 1], 2, 1)
    else {
        panic!("over the cap")
    };
    assert_eq!(r.code, "record_too_large");
    assert_eq!(
        phone
            .put(RecordKind::Assistant, &vec![7; MAX_SEALED], 2, 1)
            .map(|s| s.revision),
        Ok(2),
        "the cap itself is taken"
    );
    // Read only past the revision known: 204 with no bytes otherwise.
    assert_eq!(host.get(RecordKind::Assistant, 2), Ok(Fetched::Unchanged));
    assert_eq!(host.get(RecordKind::Assistant, 9), Ok(Fetched::Unchanged));
    let Ok(Fetched::Record(row)) = host.get(RecordKind::Assistant, 1) else {
        panic!("revision 2 is above 1")
    };
    assert_eq!(
        (row.revision, row.device.as_deref(), row.sealed.len()),
        (
            2,
            Some(p.phone.0.device.id().to_string().as_str()),
            MAX_SEALED
        )
    );
    assert_eq!(
        p.host.1.person_record("ledger", None).unwrap_err().code(),
        "unknown_record_kind"
    );
    assert_eq!(
        p.host
            .1
            .person_record("assistant", None)
            .unwrap()
            .map(|r| r.revision),
        Some(2),
        "no known: the record"
    );
}

#[test]
fn as03_two_devices_keep_the_records_through_the_stand_in() {
    let p = person();
    let reader = Reader {
        person: &p.id,
        keys: &p.keys,
        chain: &p.chain,
    };
    let (mut host, mut phone) = (
        Keeper::new(p.host.0.device.id(), None),
        Keeper::new(p.phone.0.device.id(), None),
    );
    assert!(phone.refresh(&Registry(&p.phone.1), &reader).is_empty());
    host.update_assistant(&Registry(&p.host.1), &reader, &p.host.0.signing, |r| {
        r.focus = Some("billing".into())
    })
    .unwrap();
    // The phone's change is made to the host's record, read first.
    let written = phone.update_assistant(
        &Registry(&p.phone.1),
        &reader,
        &p.phone.0.signing,
        |r: &mut AssistantRecord| r.focus = r.focus.take().map(|f| format!("{f}, then docs")),
    );
    assert_eq!(written, Ok(2));
    assert!(host.refresh(&Registry(&p.host.1), &reader).is_empty());
    let held = host.assistant().unwrap();
    assert_eq!(
        (held.revision, held.record.focus.as_deref()),
        (2, Some("billing, then docs"))
    );
    assert!(
        host.refresh(&Registry(&p.host.1), &reader).is_empty(),
        "unchanged: a 204"
    );
}
