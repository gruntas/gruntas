//! The machine names record on the stand-in (machine names MN01, R-NAME-1,
//! R-NAME-11): kind `machine_names` is stored and served as every person
//! record is, revision-checked and never opened, and misbehaved on as a
//! hostile registry would (`POST /_records/hostile`) — rolled back, forked
//! and withheld. Each is refused by the reader, which keeps the last good
//! names.

mod common;

use common::{Server, request};
use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Kind, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::machine_names::{self as names, Names};
use gruntas_client::store::{Pin, Reader, Writer};
use gruntas_client::user_key::UserKeys;

const T: u64 = 1_790_000_000;
const KIND: &str = "machine_names";

struct Me {
    client: Client,
    chain: Chain,
    keys: UserKeys,
    device: DeviceKey,
    signing: SigningKey,
}

fn me(server: &Server) -> Me {
    let (device, signing) = (DeviceKey::generate(), SigningKey::generate());
    let subject = Subject {
        kind: Kind::Device,
        name: "laptop".into(),
        os: "linux".into(),
        device: device.public(),
        signing: signing.public(),
    };
    let (chain, batch) = Chain::start(subject, &signing, None, T).unwrap();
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
    let client = Client::new(&server.at("/v1"), "krowk_sk_mn01#laptop")
        .signed_by(DeviceSigner::new(device.id(), own).shared());
    client.init_device_list(&post).unwrap();
    Me {
        client,
        chain,
        keys: UserKeys::new(batch.newest, []).unwrap(),
        device,
        signing,
    }
}

impl Me {
    fn person(&self) -> String {
        "u_mn01".into()
    }
    fn seal(&self, alias: &str, revision: u64, previous: Option<&Pin>) -> Vec<u8> {
        let mut n = Names::default();
        n.machines
            .entry(self.device.id().to_string())
            .or_default()
            .aliases
            .push(alias.into());
        let w = Writer {
            device: self.device.id(),
            signing: &self.signing,
            keys: &self.keys,
            current_generation: self.chain.generation(),
        };
        names::seal(&n, &self.person(), revision, previous, &w).unwrap()
    }
    /// The record as served to a reader that knows `known`, opened against
    /// `pin`: its alias, or the refusal's code.
    fn read(
        &self,
        known: Option<u64>,
        pin: Option<&Pin>,
    ) -> Result<Option<(String, names::Held)>, String> {
        let Some(row) = self
            .client
            .person_record(KIND, known)
            .map_err(|e| e.code())?
        else {
            return Ok(None);
        };
        let r = Reader {
            keys: &self.keys,
            chain: &self.chain,
        };
        let held = names::open(&row.sealed, row.revision, &self.person(), pin, &r)
            .map_err(|e| e.code().to_owned())?;
        Ok(Some((
            held.names.machines.values().next().unwrap().aliases[0].clone(),
            held,
        )))
    }
}

fn hostile(server: &Server, query: &str) -> u16 {
    request(
        "POST",
        &server.at(&format!("/_records/hostile?{query}")),
        "",
        "",
        "",
    )
    .status
}

#[test]
fn mn01_the_stand_in_stores_and_serves_the_names_record_revision_checked() {
    let server = Server::new();
    let m = me(&server);
    assert_eq!(
        m.client.person_record(KIND, None).unwrap_err().code(),
        "no_record"
    );
    let r1 = m.seal("one", 1, None);
    m.client.put_person_record(KIND, &r1, 1, 0).unwrap();
    let (alias, h1) = m.read(None, None).unwrap().unwrap();
    assert_eq!(alias, "one");
    assert_eq!(
        m.client.person_record(KIND, Some(1)).unwrap(),
        None,
        "nothing newer than what the reader has"
    );
    let conflict = m
        .client
        .put_person_record(KIND, &m.seal("x", 1, None), 1, 0)
        .unwrap_err();
    assert_eq!(conflict.code(), "record_conflict");
    assert_eq!(conflict.body["details"]["revision"], 1);
    m.client
        .put_person_record(KIND, &m.seal("two", 2, Some(&h1.pin)), 2, 1)
        .unwrap();
    assert_eq!(m.read(Some(1), Some(&h1.pin)).unwrap().unwrap().0, "two");
}

#[test]
fn mn01_a_hostile_stand_in_rolls_back_forks_and_withholds_and_the_reader_refuses_each() {
    let server = Server::new();
    let m = me(&server);
    assert_eq!(hostile(&server, "act=record"), 200);
    let r1 = m.seal("one", 1, None);
    m.client.put_person_record(KIND, &r1, 1, 0).unwrap();
    let (_, h1) = m.read(None, None).unwrap().unwrap();
    m.client
        .put_person_record(KIND, &m.seal("two", 2, Some(&h1.pin)), 2, 1)
        .unwrap();
    let (_, h2) = m.read(Some(1), Some(&h1.pin)).unwrap().unwrap();

    // Rolled back: revision 1 served to a reader holding 2, and again
    // relabelled as 3.
    assert_eq!(
        hostile(&server, &format!("act=serve&kind={KIND}&index=0")),
        200
    );
    assert_eq!(m.read(Some(2), Some(&h2.pin)).unwrap_err(), "rollback");
    assert_eq!(
        hostile(
            &server,
            &format!("act=serve&kind={KIND}&index=0&revision=3")
        ),
        200
    );
    assert_eq!(m.read(Some(2), Some(&h2.pin)).unwrap_err(), "rollback");

    // Forked: from revision 1 served again, another write at revision 2.
    assert_eq!(
        hostile(&server, &format!("act=serve&kind={KIND}&index=0")),
        200
    );
    m.client
        .put_person_record(KIND, &m.seal("other", 2, Some(&h1.pin)), 2, 1)
        .unwrap();
    assert_eq!(m.read(Some(1), Some(&h2.pin)).unwrap_err(), "fork");

    // Withheld: a newer write lands, the reader keeps being served the old.
    let (_, other) = m.read(Some(1), None).unwrap().unwrap();
    assert_eq!(hostile(&server, &format!("act=withhold&kind={KIND}")), 200);
    m.client
        .put_person_record(KIND, &m.seal("three", 3, Some(&other.pin)), 3, 2)
        .unwrap();
    assert_eq!(
        m.client.person_record(KIND, Some(2)).unwrap(),
        None,
        "the newer write is withheld"
    );
    assert_eq!(hostile(&server, &format!("act=release&kind={KIND}")), 200);
    assert_eq!(
        m.read(Some(2), Some(&other.pin)).unwrap().unwrap().0,
        "three"
    );

    assert_eq!(
        hostile(&server, &format!("act=serve&kind={KIND}&index=99")),
        404
    );
    assert_eq!(hostile(&server, "act=serve&kind=nope&index=0"), 404);
    assert_eq!(hostile(&server, "act=shrug"), 422);
}
