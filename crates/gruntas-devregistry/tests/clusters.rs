//! A workspace's people list and cluster records on the stand-in (CL01,
//! R-CLU-26): stored as opaque bytes, served in order with their head, a
//! write that does not chain refused, and a people-list entry no reader
//! would take refused before it is kept. The cluster records are the
//! shared vectors' (`gruntas-core/tests/fixtures/people_list_vectors.json`).

mod common;

use common::Server;
use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Kind, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::people_list::{Change, PeopleList, Person, SignedEntry, Signer};
use serde_json::Value;

const VECTORS: &str = include_str!("../../gruntas-core/tests/fixtures/people_list_vectors.json");
const WS: &str = "ws_acme";

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

/// A person with one machine and a device list on the stand-in, so the
/// machine's calls are signed.
struct Who {
    client: Client,
    chain: Chain,
    device: gruntas_client::e2e::DeviceId,
    signing: SigningKey,
    name: &'static str,
}

fn person(server: &Server, name: &'static str) -> Who {
    let (key, signing) = (DeviceKey::generate(), SigningKey::generate());
    let me = Subject {
        kind: Kind::Device,
        name: "laptop".into(),
        os: "linux".into(),
        device: key.public(),
        signing: signing.public(),
    };
    let (chain, batch) = Chain::start(me, &signing, None, T).unwrap();
    let post = ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes())))
            .collect(),
        links: Vec::new(),
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), e2e::hex(w)))
            .collect(),
        start_over: false,
    };
    let own = SigningKey::from_secret(&*signing.secret_bytes()).unwrap();
    let client = Client::new(
        &server.at("/v1"),
        &format!("krowk_sk_business_{name}#laptop"),
    )
    .signed_by(DeviceSigner::new(key.id(), own).shared());
    client.init_device_list(&post).unwrap();
    Who {
        client,
        chain,
        device: key.id(),
        signing,
        name,
    }
}

impl Who {
    fn me(&self) -> Person {
        Person {
            root: self.chain.root(),
            epoch: 1,
            device_seq: self.chain.head().seq,
            user: format!("user_{}", self.name),
            name: self.name.into(),
        }
    }
    fn signer(&self) -> Signer {
        Signer {
            root: self.chain.root(),
            device_seq: self.chain.head().seq,
            device: self.device,
        }
    }
    fn sign(&self, list: &PeopleList, change: Change, at: u64) -> SignedEntry {
        list.next_entry(change, self.signer(), at)
            .sign(&self.signing)
            .unwrap()
    }
}

const T: u64 = 1_790_000_000;

fn append(
    c: &Client,
    es: &[&SignedEntry],
) -> Result<Option<gruntas_api::clusters::Head>, gruntas_api::error::Error> {
    let refs: Vec<(&[u8], &[u8])> = es
        .iter()
        .map(|e| (&e.bytes[..], &e.signature[..]))
        .collect();
    c.append_people(WS, &refs)
}

fn parts(e: &Value) -> (Vec<u8>, Vec<u8>) {
    (unhex(&e["bytes"]), unhex(&e["signature"]))
}

#[test]
fn cl01_the_stand_in_serves_and_appends_the_people_list_refusing_a_write_that_does_not_chain() {
    let server = Server::new();
    let (alice, bob) = (person(&server, "alice"), person(&server, "bob"));
    let chains = [alice.chain.clone(), bob.chain.clone()];

    let empty = alice.client.people_list(WS).unwrap();
    assert_eq!((empty.entries.len(), empty.head), (0, None));
    let (l0, e0) = PeopleList::start(
        WS,
        alice.me(),
        &alice.chain,
        alice.device,
        &alice.signing,
        T,
    )
    .unwrap();
    let e1 = alice.sign(&l0, Change::Add(bob.me()), T + 1);
    let l1 = l0.extend(&e1, &chains).unwrap();
    let e2 = alice.sign(&l1, Change::CreateCluster("design".into()), T + 2);
    let l2 = l1.extend(&e2, &chains).unwrap();
    // Not starting at 0.
    assert_eq!(
        append(&alice.client, &[&e1]).unwrap_err().code(),
        "people_list_conflict"
    );

    let head = append(&alice.client, &[&e0, &e1]).unwrap().unwrap();
    assert_eq!((head.seq, head.hash), (1, l1.head().hash.to_vec()));
    // A gap, a replay of the head, and a fork at seq 2: each refused whole.
    let e3 = alice.sign(&l2, Change::Refresh, T + 3);
    let fork = alice.sign(&l1, Change::Refresh, T + 2);
    for bad in [vec![&e3], vec![&e1], vec![&e2, &fork]] {
        let e = append(&alice.client, &bad).unwrap_err();
        assert_eq!(
            (e.status, e.code()),
            (409, "people_list_conflict".to_owned())
        );
        assert_eq!(e.body["details"]["head"]["seq"], 1);
    }
    // An entry that chains but no reader takes — bob is not an admin — is
    // refused before it is kept, so it can never freeze the list.
    let by_bob = bob.sign(&l1, Change::Refresh, T + 2);
    let e = append(&bob.client, &[&by_bob]).unwrap_err();
    assert_eq!(
        (e.status, e.code(), e.body["details"]["code"].as_str()),
        (422, "people_list_refused".to_owned(), Some("not_admin"))
    );
    assert_eq!(alice.client.people_list(WS).unwrap().entries.len(), 2);
    // Another workspace's reader refuses this one's entry 0 on the stand-in too.
    assert_eq!(
        alice
            .client
            .append_people("ws_other", &[(&e0.bytes[..], &e0.signature[..])])
            .unwrap_err()
            .code(),
        "people_list_refused"
    );

    append(&alice.client, &[&e2, &e3]).unwrap();
    let served = bob.client.people_list(WS).unwrap();
    assert_eq!(served.head.unwrap().seq, 3);
    let es: Vec<SignedEntry> = served
        .entries
        .iter()
        .map(|e| SignedEntry::from_parts(e.bytes.clone(), &e.signature).unwrap())
        .collect();
    assert_eq!(es, vec![e0, e1, e2, e3], "byte for byte, in order");
    let l = PeopleList::verify(&es, Some(l1.head()), &chains, WS).unwrap();
    assert!(l.cluster("design").is_some() && l.person(&bob.chain.root()).is_some());
}

#[test]
fn cl01_the_stand_in_keeps_each_machines_newest_cluster_record_at_the_next_revision() {
    let v: Value = serde_json::from_str(VECTORS).unwrap();
    let rec = |case: &str| {
        parts(
            v["clusterRecords"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["case"] == case)
                .unwrap(),
        )
    };
    let (joined, left, named) = (
        rec("a machine joins the default cluster"),
        rec("it leaves again"),
        rec("a machine joins a named cluster"),
    );
    let server = Server::new();
    let c = person(&server, "alice").client;

    assert_eq!(c.cluster_records(WS).unwrap().len(), 0);
    // Revision 2 before 1 does not chain.
    assert_eq!(
        c.put_cluster_record(WS, &left.0, &left.1)
            .unwrap_err()
            .code(),
        "record_conflict"
    );
    assert_eq!(c.put_cluster_record(WS, &joined.0, &joined.1).unwrap(), 1);
    assert_eq!(c.put_cluster_record(WS, &named.0, &named.1).unwrap(), 1);
    let again = c.put_cluster_record(WS, &joined.0, &joined.1).unwrap_err();
    assert_eq!(
        (again.code(), &again.body["details"]["revision"]),
        ("record_conflict".to_owned(), &serde_json::json!(1))
    );
    assert_eq!(c.put_cluster_record(WS, &left.0, &left.1).unwrap(), 2);
    let served: Vec<Vec<u8>> = c
        .cluster_records(WS)
        .unwrap()
        .into_iter()
        .map(|r| r.bytes)
        .collect();
    assert_eq!(
        served,
        vec![named.0.clone(), left.0.clone()],
        "the newest of each, in the order written"
    );
    // A record about another workspace is not this one's.
    assert_eq!(
        c.put_cluster_record("ws_other", &named.0, &named.1)
            .unwrap_err()
            .code(),
        "invalid"
    );
}

/// CL04b (R-CLU-14): a shared machine writes a teammate's session as its
/// holder, under `/workspaces/:ws/members/:user`, and it lands in the
/// teammate's sessions, where their own calls read it and the holder's
/// person's never do. Only a member holds for another member, only for a
/// session it created so.
#[test]
fn cl04b_a_holder_writes_a_teammates_session_into_their_sessions_and_nowhere_else() {
    let server = Server::new();
    let (maya, dana, eve, mallory) = (
        person(&server, "maya"),
        person(&server, "dana"),
        person(&server, "eve"),
        person(&server, "mallory"),
    );
    let ws = maya.client.verify_key().unwrap().workspace;
    for who in [&dana, &eve] {
        let email = who.client.verify_key().unwrap().email;
        maya.client.invite_member(&ws, &email).unwrap();
    }
    let dana_user = dana.client.verify_key().unwrap().user_id;
    let id = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
    let wrapped = format!("01{}", "ab".repeat(73));
    let desk = maya.client.holder_for(&ws, &dana_user);
    desk.put_sync_session(id, &wrapped, None, None, None)
        .unwrap();
    let lease = desk
        .acquire_lease(id, &maya.device.to_string(), 60, "development")
        .unwrap();
    assert!(
        !lease.relay_ticket.is_empty(),
        "a host ticket for the holder's device"
    );
    // Dana's: read with her own calls, and nobody's else.
    let s = dana.client.show_sync_session(id).unwrap();
    assert_eq!(
        (s.owner_user_id.as_str(), s.wrapped_key.as_str()),
        (dana_user.as_str(), wrapped.as_str())
    );
    assert_eq!(
        maya.client.show_sync_session(id).unwrap_err().status,
        404,
        "never in the holder's own sessions"
    );
    // Another member can't reach the session Maya's machine hosts, nor
    // hold for Dana's own sessions; an outsider holds for no one; nobody
    // holds for themselves.
    let other = eve.client.holder_for(&ws, &dana_user);
    assert_eq!(other.show_sync_session(id).unwrap_err().status, 404);
    assert_eq!(
        other
            .acquire_lease(id, &eve.device.to_string(), 60, "development")
            .unwrap_err()
            .status,
        404
    );
    let own = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c";
    dana.client
        .put_sync_session(own, &wrapped, None, None, None)
        .unwrap();
    assert_eq!(
        desk.acquire_lease(own, &maya.device.to_string(), 60, "development")
            .unwrap_err()
            .status,
        404,
        "a teammate's own session is never a holder's"
    );
    assert_eq!(
        mallory
            .client
            .holder_for(&ws, &dana_user)
            .put_sync_session(
                "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5d",
                &wrapped,
                None,
                None,
                None
            )
            .unwrap_err()
            .status,
        404
    );
    let maya_user = maya.client.verify_key().unwrap().user_id;
    assert_eq!(
        dana.client
            .holder_for(&ws, &dana_user)
            .show_sync_session(id)
            .unwrap_err()
            .status,
        404
    );
    assert_eq!(
        dana.client
            .holder_for(&ws, &maya_user)
            .show_sync_session(own)
            .unwrap_err()
            .status,
        404
    );
    // Sessions alone: nothing else of Dana's is under it.
    assert_eq!(desk.list_sync_sessions("", 10).unwrap_err().status, 404);
}
