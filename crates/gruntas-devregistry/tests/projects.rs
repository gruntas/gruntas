//! The Project record and the ledger record on the stand-in (projects
//! PJ01, R-PRJ-7, R-PRJ-19): stored and served as any central store
//! record, and misbehaved on as CS10's hostile registry does — a Project
//! record rolled back (which would un-rename a project) and forked, a
//! ledger record withheld and then served late. Each is refused or shown
//! for what it is by the reader, never applied.

mod common;

use common::{Server, request};
use gruntas_api::Client;
use gruntas_api::state::{Hint, Kind as WireKind, Put};
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Kind, Subject};
use gruntas_client::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::store::ledger::{self, Activity, LedgerProject, LedgerRecord};
use gruntas_client::store::project::{self, ProjectRecord, Repo, Scope};
use gruntas_client::store::{IdKey, Kind as StoreKind, Reader, RecordId, Stored, Writer};
use gruntas_client::user_key::UserKeys;
use std::time::Duration;

const T: u64 = 1_790_000_000;
const ORIGIN: &str = "github.com/trip1/gruntas";

struct Me {
    client: Client,
    chain: Chain,
    keys: UserKeys,
    device: DeviceKey,
    signing: SigningKey,
    ids: IdKey,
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
    let client = Client::new(&server.at("/v1"), "krowk_sk_pj01#laptop")
        .signed_by(DeviceSigner::new(device.id(), own).shared());
    client.init_device_list(&post).unwrap();
    Me {
        client,
        chain,
        keys: UserKeys::new(batch.newest, []).unwrap(),
        device,
        signing,
        ids: IdKey::mint(),
    }
}

impl Me {
    fn writer(&self) -> Writer<'_> {
        Writer {
            device: self.device.id(),
            signing: &self.signing,
            keys: &self.keys,
            current_generation: self.chain.generation(),
        }
    }
    fn reader(&self) -> Reader<'_> {
        Reader {
            keys: &self.keys,
            chain: &self.chain,
        }
    }
    fn put(&self, kind: WireKind, id: &RecordId, version: u64, sealed: &[u8]) {
        let id = id.to_string();
        self.client
            .put_state_record(&Put {
                id: &id,
                kind,
                version,
                replaces: version - 1,
                hint: Hint::None,
                sealed,
            })
            .unwrap();
    }
    /// The record at `id` as the feed serves it now, if it does.
    fn served(&self, id: &RecordId, kind: StoreKind) -> Option<Stored> {
        let feed = self.client.state_feed(0, Duration::ZERO).unwrap();
        feed.records
            .iter()
            .find(|r| r.id == id.to_string() && !r.sealed.is_empty())
            .map(|r| Stored {
                id: *id,
                kind,
                version: r.version,
                sealed: r.sealed.clone(),
            })
    }
}

fn hostile(server: &Server, act: &str) {
    let r = request(
        "POST",
        &server.at(&format!("/_state_store/hostile?act={act}")),
        "",
        "",
        "",
    );
    assert_eq!(r.status, 200, "{}", r.text());
}

fn record(ids: &IdKey, name: &str) -> ProjectRecord {
    ProjectRecord {
        id: e2e::hex(&ids.canonical_project(ORIGIN).0),
        name: name.into(),
        alias: "gruntas".into(),
        cluster: None,
        scope: Scope::personal(),
        repos: vec![Repo {
            origins: vec![ORIGIN.into()],
            path: None,
            extra: Default::default(),
        }],
        extra: Default::default(),
    }
}

#[test]
fn pj01_the_stand_in_stores_serves_rolls_back_and_forks_a_project_record() {
    let server = Server::new();
    let m = me(&server);
    hostile(&server, "record");
    let (id, v1) = project::seal_project(
        &record(&m.ids, "trip1/gruntas"),
        1,
        None,
        &m.ids,
        &m.writer(),
    )
    .unwrap();
    m.put(WireKind::Project, &id, 1, &v1.bytes);
    let (_, v2) = project::seal_project(
        &record(&m.ids, "gruntas"),
        2,
        Some(&v1.bytes),
        &m.ids,
        &m.writer(),
    )
    .unwrap();
    m.put(WireKind::Project, &id, 2, &v2.bytes);

    let served = m
        .served(&id, StoreKind::Project)
        .expect("the feed serves the project record");
    let (got, opened) = project::open_project(&served, Some(&v1.pin), &m.ids, &m.reader()).unwrap();
    assert_eq!(
        (got.name.as_str(), opened.pin),
        ("gruntas", v2.pin),
        "the rename, chaining from the pinned version"
    );

    // The registry serves version 1 again: un-renaming the project.
    hostile(&server, &format!("serve&id={id}&index=0"));
    let rolled = m.served(&id, StoreKind::Project).unwrap();
    assert_eq!(
        project::open_project(&rolled, Some(&v2.pin), &m.ids, &m.reader())
            .unwrap_err()
            .code(),
        "rollback"
    );

    // A writer that saw version 1 writes another version 2 over it: two
    // version 2s now exist, and a reader holding the first refuses the other.
    let (_, other) = project::seal_project(
        &record(&m.ids, "gruntas-other"),
        2,
        Some(&v1.bytes),
        &m.ids,
        &m.writer(),
    )
    .unwrap();
    m.put(WireKind::Project, &id, 2, &other.bytes);
    let forked = m.served(&id, StoreKind::Project).unwrap();
    assert_eq!(
        project::open_project(&forked, Some(&v2.pin), &m.ids, &m.reader())
            .unwrap_err()
            .code(),
        "fork"
    );
}

#[test]
fn pj01_the_stand_in_withholds_a_ledger_record_and_serves_it_late() {
    let server = Server::new();
    let m = me(&server);
    let project = LedgerProject::Project(m.ids.canonical_project(ORIGIN));
    let day = LedgerRecord {
        device: m.device.id().to_string(),
        project,
        day: "2026-12-12".into(),
        written_at: "2026-12-12T09:15:00Z".into(),
        activity: Activity {
            sessions: 1,
            turns: 4,
            active_minutes: 9,
        },
        cost: Vec::new(),
    };
    let (id, v1) = ledger::seal_ledger(&day, 1, None, &m.ids, &m.writer()).unwrap();
    // The stand-in keeps a store per person from their first write, and
    // holds back from every feed what it is told to, written before or after.
    m.put(WireKind::Ledger, &id, 1, &v1.bytes);
    hostile(
        &server,
        &format!("withhold&device={}&kind=ledger", m.device.id()),
    );
    assert!(
        m.served(&id, StoreKind::Ledger).is_none(),
        "withheld: the reader undercounts, never invents"
    );
    hostile(&server, "release");
    let late = m.served(&id, StoreKind::Ledger).expect("served late");
    let (got, _) = ledger::open_ledger(&late, None, &m.ids, &m.reader()).unwrap();
    assert_eq!(got.activity, day.activity);
}
