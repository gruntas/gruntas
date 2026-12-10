//! A workspace's people list and cluster records on the stand-in (CL01,
//! R-CLU-26): stored as opaque bytes, served in order with their head,
//! and a write that does not chain refused. The entries and records are
//! the shared vectors' (`gruntas-core/tests/fixtures/
//! people_list_vectors.json`), so what comes back verifies as a client
//! verifies it.

mod common;

use common::Server;
use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Kind, SignedEntry as DeviceEntry, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::people_list::{PeopleList, SignedEntry};
use serde_json::Value;

const VECTORS: &str = include_str!("../../gruntas-core/tests/fixtures/people_list_vectors.json");
const WS: &str = "ws_acme";

fn unhex(v: &Value) -> Vec<u8> {
    e2e::unhex(v.as_str().unwrap()).unwrap()
}

/// A device with a device list on the stand-in, so its calls are signed.
fn device(server: &Server) -> Client {
    let (key, signing) = (DeviceKey::generate(), SigningKey::generate());
    let me = Subject {
        kind: Kind::Device,
        name: "laptop".into(),
        os: "linux".into(),
        device: key.public(),
        signing: signing.public(),
    };
    let (_, batch) = Chain::start(me, &signing, None, 1_790_000_000).unwrap();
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
    let client = Client::new(&server.at("/v1"), "krowk_sk_owner#laptop")
        .signed_by(DeviceSigner::new(key.id(), signing).shared());
    client.init_device_list(&post).unwrap();
    client
}

fn parts(e: &Value) -> (Vec<u8>, Vec<u8>) {
    (unhex(&e["bytes"]), unhex(&e["signature"]))
}

fn append(
    c: &Client,
    es: &[Value],
) -> Result<Option<gruntas_api::clusters::Head>, gruntas_api::error::Error> {
    let owned: Vec<_> = es.iter().map(parts).collect();
    let refs: Vec<(&[u8], &[u8])> = owned.iter().map(|(b, s)| (&b[..], &s[..])).collect();
    c.append_people(WS, &refs)
}

#[test]
fn cl01_the_stand_in_serves_and_appends_the_people_list_refusing_a_write_that_does_not_chain() {
    let v: Value = serde_json::from_str(VECTORS).unwrap();
    let list = v["list"].as_array().unwrap();
    let server = Server::new();
    let c = device(&server);

    let empty = c.people_list(WS).unwrap();
    assert_eq!((empty.entries.len(), empty.head), (0, None));
    // Not starting at 0.
    assert_eq!(
        append(&c, &list[1..2]).unwrap_err().code(),
        "people_list_conflict"
    );

    let head = append(&c, &list[..3]).unwrap().unwrap();
    assert_eq!(
        (head.seq, e2e::hex(&head.hash)),
        (2, list[2]["hash"].as_str().unwrap().to_owned())
    );
    // A gap, a replay of the head, an entry whose prev is not the head's
    // (a fork), and a post whose second entry does not chain on its first:
    // each refused whole, the list as it was.
    let forked = &v["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["case"] == "an entry whose prev is not the head's hash")
        .unwrap()["entries"][2];
    for bad in [
        vec![list[4].clone()],
        vec![list[2].clone()],
        vec![forked.clone()],
        vec![list[3].clone(), list[5].clone()],
    ] {
        let e = append(&c, &bad).unwrap_err();
        assert_eq!(
            (e.status, e.code()),
            (409, "people_list_conflict".to_owned())
        );
        assert_eq!(e.body["details"]["head"]["seq"], 2);
    }
    assert_eq!(c.people_list(WS).unwrap().entries.len(), 3);

    append(&c, &list[3..]).unwrap();
    let served = c.people_list(WS).unwrap();
    assert_eq!(served.head.unwrap().seq, list.len() as u64 - 1);
    let es: Vec<SignedEntry> = served
        .entries
        .iter()
        .map(|e| SignedEntry::from_parts(e.bytes.clone(), &e.signature).unwrap())
        .collect();
    for (e, want) in es.iter().zip(list) {
        assert_eq!(e2e::hex(&e.bytes), want["bytes"].as_str().unwrap());
    }
    let chains: Vec<Chain> = v["chains"]
        .as_object()
        .unwrap()
        .values()
        .map(|es| {
            Chain::verify(
                &es.as_array()
                    .unwrap()
                    .iter()
                    .map(|e| {
                        DeviceEntry::from_parts(unhex(&e["bytes"]), &unhex(&e["signatures"]))
                            .unwrap()
                    })
                    .collect::<Vec<_>>(),
                None,
            )
            .unwrap()
        })
        .collect();
    assert_eq!(
        PeopleList::verify(&es, None, &chains).unwrap().head().seq,
        list.len() as u64 - 1
    );
    // Another workspace's list is its own.
    assert_eq!(c.people_list("ws_other").unwrap().entries.len(), 0);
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
    let c = device(&server);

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
