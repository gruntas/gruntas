//! The person, their machines, a browser and a new machine, against the
//! stand-in registry in this process: what `add_by_link.rs` drives.

#![allow(dead_code)]

use gruntas_api::sync::{ListPost, Pairing, PairingStep};
use gruntas_api::{Client, Error, LoginAction};
use gruntas_client::add_link::Route;
use gruntas_client::add_machine::{
    self, AddMachine, AtTerminal, Locks, Order, PinWitness, Record, RequestKind,
};
use gruntas_client::approval::{self, Approval, ApprovalKey, ApprovalKeys};
use gruntas_client::assistant::{RecordKind, RecordStore, seal_record};
use gruntas_client::device_chain::{Batch, Chain, Change, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{DeviceId, DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::keystore::{Keystore, MemoryStorage};
use gruntas_client::pairing::{Binding, NewDevice, PairingCode, PeerKind};
use gruntas_client::pairing_join::{self, JoinFailed, Joined, Mailbox};
use gruntas_client::user_key::{UserKey, UserKeys};
use gruntas_harness::sync::add_link::{self, Adding};
use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
use gruntas_harness::sync::records::Registry;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_addlink";
pub const T0: u64 = 1_790_000_000;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

pub fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How the order `host` took up last ended.
pub fn outcome(host: &Introductions) -> String {
    until("the order's outcome", || {
        host.add_outcomes().last().map(|(_, c)| c.clone())
    })
}

/// How the order `id` ended at `host`.
pub fn outcome_of(host: &Introductions, id: &str) -> String {
    until("the order's outcome", || {
        host.add_outcomes()
            .into_iter()
            .find(|(o, _)| o == id)
            .map(|(_, c)| c)
    })
}

/// How each order `host` took up ended, once there are `n`.
pub fn outcomes(host: &Introductions, n: usize) -> Vec<String> {
    until("the orders' outcomes", || {
        (host.add_outcomes().len() >= n)
            .then(|| host.add_outcomes().into_iter().map(|(_, c)| c).collect())
    })
}

/// A golden onboarding screen (`tests/fixtures/journeys`), which the
/// screens lint holds (`onboarding_screens.rs`); `GRUNTAS_BLESS=1`
/// rewrites it.
pub fn golden(name: &str, text: &str) {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/journeys/{name}.txt"));
    if std::env::var_os("GRUNTAS_BLESS").is_some() {
        std::fs::write(&file, text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&file).unwrap_or_default(),
        text,
        "{} (GRUNTAS_BLESS=1 rewrites it)",
        file.display()
    );
}

/// A device's keys, kept as bytes so each use makes its own.
pub struct Dev {
    device: [u8; 32],
    signing: [u8; 32],
    key: String,
}

impl Dev {
    pub fn new(tag: &str) -> Dev {
        Dev {
            device: *DeviceKey::generate().secret_bytes(),
            signing: *SigningKey::generate().secret_bytes(),
            key: format!("{TOKEN}#{tag}"),
        }
    }

    /// The keys the keystore in gruntas's `home` keeps, made there, as a
    /// real `gruntas` run there signs with them.
    fn kept(tag: &str, home: &std::path::Path) -> Dev {
        let store = Keystore::new(home);
        Dev {
            device: *store.device_key().unwrap().secret_bytes(),
            signing: *store.signing_key().unwrap().secret_bytes(),
            key: format!("{TOKEN}#{tag}"),
        }
    }

    pub fn dk(&self) -> DeviceKey {
        DeviceKey::from_secret(&self.device).unwrap()
    }

    pub fn sk(&self) -> SigningKey {
        SigningKey::from_secret(&self.signing).unwrap()
    }

    pub fn id(&self) -> DeviceId {
        self.dk().id()
    }

    fn subject(&self, kind: Kind, name: &str) -> Subject {
        Subject {
            kind,
            name: name.into(),
            os: "Linux".into(),
            device: self.dk().public(),
            signing: self.sk().public(),
        }
    }

    pub fn client(&self, url: &str) -> Client {
        Client::new(url, &self.key).signed_by(DeviceSigner::new(self.id(), self.sk()).shared())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pinned {
    Yes,
    No,
}

/// The person: two machines, `laptop` (0) and `server` (1), each with a
/// gruntas home of its own, and a browser, `Safari`, whose approval key is
/// published and, with `Pinned::Yes`, pinned at the laptop's terminal.
pub struct World {
    pub registry: gruntas_devregistry::Running,
    pub url: String,
    pub machines: Vec<Dev>,
    pub browser: Dev,
    pub approver: ApprovalKey,
    pub person: String,
    /// The list as the person's machines hold it, current.
    list: Arc<Mutex<(Chain, Vec<SignedEntry>, UserKey)>>,
    /// The older generations, each wrapped under the next, as a machine
    /// that was listed through a rotation holds them.
    links: Arc<Mutex<Vec<Vec<u8>>>>,
    homes: Vec<PathBuf>,
    /// Every command each machine was delivered, as a hostile registry
    /// keeps them to deliver again.
    delivered: Mutex<Vec<Vec<gruntas_api::sync::DeliveredCommand>>>,
}

fn post_of(b: &Batch) -> ListPost {
    ListPost {
        entries: b
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect(),
        links: b.links.iter().map(|l| hex(l)).collect(),
        wraps: b
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), hex(w)))
            .collect(),
        start_over: false,
    }
}

impl World {
    pub fn new(pinned: Pinned) -> World {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        // Each machine's gruntas home, `<root>/<n>/.gruntas`, whose
        // keystore holds its keys, so a real `gruntas` (HOME `<root>/<n>`)
        // runs as that machine (`gruntas`).
        let homes: Vec<PathBuf> = (0..2)
            .map(|n| {
                let home = std::env::temp_dir()
                    .join(format!(
                        "gruntas-add-by-link-{}-{n}-{}",
                        std::process::id(),
                        hex(&gruntas_client::e2e::random::<8>())
                    ))
                    .join(".gruntas");
                std::fs::create_dir_all(home.join("sessions")).unwrap();
                std::fs::write(
                    home.join(gruntas_api::home::CONFIG),
                    r#"{"remote":"steer"}"#,
                )
                .unwrap();
                home
            })
            .collect();
        let machines = vec![
            Dev::kept("laptop", &homes[0]),
            Dev::kept("server", &homes[1]),
        ];
        let browser = Dev::new("browser");
        let (chain, start) = Chain::start(
            machines[0].subject(Kind::Device, "laptop"),
            &machines[0].sk(),
            None,
            T0,
        )
        .unwrap();
        let user = start.newest.clone();
        let mut first = post_of(&start);
        first.wraps = vec![(
            machines[0].id().to_string(),
            hex(&user.wrap_to(&machines[0].dk().public()).unwrap()),
        )];
        machines[0].client(&url).init_device_list(&first).unwrap();
        let (chain, added) = chain
            .batch(
                &user,
                vec![
                    Change::Add(machines[1].subject(Kind::Device, "server")),
                    Change::Add(browser.subject(Kind::Browser, "Safari")),
                ],
                machines[0].id(),
                &machines[0].sk(),
                T0 + 1,
            )
            .unwrap();
        machines[0]
            .client(&url)
            .append_device_list(&post_of(&added))
            .unwrap();
        machines[1].client(&url).claim_key_device().unwrap();
        browser.client(&url).claim_key_device().unwrap();
        let entries: Vec<SignedEntry> = start
            .entries
            .iter()
            .chain(added.entries.iter())
            .cloned()
            .collect();
        let person = machines[0].client(&url).user_id().unwrap();
        let keys = UserKeys::new(user.clone(), []).unwrap();
        // The browser publishes its approval key.
        let approver = ApprovalKey::from_seed(&[7; 32]).unwrap();
        let published =
            approval::publish(&person, &browser.id(), &browser.sk(), &approver).unwrap();
        let record = ApprovalKeys::default().with(published, &chain);
        let sealed = seal_record(
            &record,
            &person,
            1,
            &browser.id(),
            &browser.sk(),
            &keys,
            chain.generation(),
        )
        .unwrap();
        Registry(&browser.client(&url))
            .put(RecordKind::ApprovalKeys, &sealed, 1, 0)
            .unwrap();
        let w = World {
            registry,
            url,
            machines,
            browser,
            approver,
            person,
            list: Arc::new(Mutex::new((chain, entries, user))),
            links: Arc::default(),
            homes,
            delivered: Mutex::new(vec![Vec::new(), Vec::new()]),
        };
        if pinned == Pinned::Yes {
            // Pinned at the laptop's terminal, and published to every machine.
            let (chain, keys) = w.list();
            let listed = record.listed(&w.person, &chain).remove(0);
            let pin = add_machine::pin(
                &w.person,
                &w.machines[0].id(),
                &w.machines[0].sk(),
                &listed,
                PinWitness::Terminal(AtTerminal::confirm(true, true, false).unwrap()),
            )
            .unwrap();
            w.publish(
                0,
                &Record {
                    pins: vec![pin],
                    locks: Vec::new(),
                },
                &chain,
                &keys,
            );
        }
        w
    }

    /// A third machine, `desk` (2), with a gruntas home of its own, added
    /// to the list by the laptop (which rotates no key): one that is
    /// neither the laptop nor a machine it adds, for an unlock taken
    /// elsewhere (to-do 10619423892's second review).
    pub fn add_desk(&mut self) {
        let home = std::env::temp_dir()
            .join(format!(
                "gruntas-add-by-link-{}-2-{}",
                std::process::id(),
                hex(&gruntas_client::e2e::random::<8>())
            ))
            .join(".gruntas");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(
            home.join(gruntas_api::home::CONFIG),
            r#"{"remote":"steer"}"#,
        )
        .unwrap();
        let desk = Dev::kept("desk", &home);
        {
            let mut l = self.list.lock().unwrap();
            let (next, batch) =
                l.0.batch(
                    &l.2,
                    vec![Change::Add(desk.subject(Kind::Device, "desk"))],
                    self.machines[0].id(),
                    &self.machines[0].sk(),
                    now(),
                )
                .unwrap();
            self.machines[0]
                .client(&self.url)
                .append_device_list(&post_of(&batch))
                .unwrap();
            l.1.extend(batch.entries.iter().cloned());
            l.0 = next;
        }
        desk.client(&self.url).claim_key_device().unwrap();
        self.machines.push(desk);
        self.homes.push(home);
        self.delivered.lock().unwrap().push(Vec::new());
    }

    /// The list now, and the person's keys.
    pub fn list(&self) -> (Chain, UserKeys) {
        let l = self.list.lock().unwrap();
        (
            l.0.clone(),
            UserKeys::new(l.2.clone(), self.links.lock().unwrap().clone()).unwrap(),
        )
    }

    pub fn entries(&self) -> (Chain, Vec<SignedEntry>, UserKey) {
        self.list.lock().unwrap().clone()
    }

    pub fn user(&self) -> UserKey {
        self.list.lock().unwrap().2.clone()
    }

    /// The machines on the list as the registry serves it: id and name.
    pub fn listed(&self) -> Vec<(DeviceId, String)> {
        let served = self.machines[0]
            .client(&self.url)
            .device_list_all()
            .unwrap();
        let entries: Vec<SignedEntry> = served
            .entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    gruntas_client::e2e::unhex(&e.entry).unwrap(),
                    &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect();
        Chain::verify(&entries, None)
            .unwrap()
            .devices()
            .iter()
            .map(|d| (d.id(), d.name.clone()))
            .collect()
    }

    /// The list as the registry serves it taken as the one the person's
    /// machines hold: after a machine was added by a real command, which
    /// rotates no key.
    pub fn reread(&self) {
        let served = self.machines[0]
            .client(&self.url)
            .device_list_all()
            .unwrap();
        let entries: Vec<SignedEntry> = served
            .entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    gruntas_client::e2e::unhex(&e.entry).unwrap(),
                    &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let chain = Chain::verify(&entries, None).unwrap();
        let mut l = self.list.lock().unwrap();
        (l.0, l.1) = (chain, entries);
    }

    pub fn publish(&self, n: usize, record: &Record, chain: &Chain, keys: &UserKeys) {
        let api = self.machines[n].client(&self.url);
        let w = add_link::Writer {
            api: &api,
            person: &self.person,
            keys,
            chain,
            device: self.machines[n].id(),
            signing: &self.machines[n].sk(),
        };
        add_link::publish(&w, record).unwrap();
    }

    /// Lock mode turned on at machine `n`'s terminal, and published.
    pub fn lock(&self, n: usize) {
        let (chain, keys) = self.list();
        let lock = Locks::default()
            .lock(
                &self.person,
                jiff::Timestamp::now(),
                &self.machines[n].id(),
                &self.machines[n].sk(),
                AtTerminal::confirm(true, true, false).unwrap(),
            )
            .unwrap();
        self.publish(
            n,
            &Record {
                pins: Vec::new(),
                locks: vec![lock],
            },
            &chain,
            &keys,
        );
    }

    /// A real `gruntas <args>` run as machine `n`: its home, its key, and
    /// the list and the person's keys as the machines hold them now, with
    /// nothing else of this machine's (no harness marker, no `CI`). Run on
    /// a pty, it is a person at that machine's terminal.
    pub fn gruntas_on(&self, n: usize, args: &[&str]) -> std::process::Command {
        let store = Keystore::new(&self.homes[n]);
        {
            let l = self.list.lock().unwrap();
            store
                .save_user_keys(
                    &UserKeys::new(l.2.clone(), self.links.lock().unwrap().clone()).unwrap(),
                )
                .unwrap();
            store.save_device_list(&l.1).unwrap();
        }
        let home = self.homes[n].parent().unwrap();
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", &self.url)
            .env("GRUNTAS_TOKEN", &self.machines[n].key)
            .env("GRUNTAS_DEVICE_NAME", ["laptop", "server", "desk"][n])
            .current_dir(home);
        c
    }

    /// A gruntas home for a new machine, `studio`, with no keys on the list:
    /// what a real `gruntas sync join` run there (`gruntas_at`) joins as
    /// (D9's carry, to-do 10619423892).
    pub fn new_home(&self) -> PathBuf {
        let home = std::env::temp_dir()
            .join(format!(
                "gruntas-add-by-link-{}-studio-{}",
                std::process::id(),
                hex(&gruntas_client::e2e::random::<8>())
            ))
            .join(".gruntas");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        std::fs::write(
            home.join(gruntas_api::home::CONFIG),
            r#"{"remote":"steer"}"#,
        )
        .unwrap();
        home
    }

    /// A real `gruntas <args>` run on the machine whose home is `home` (a
    /// `new_home`), signed in as the person, as `gruntas_on` runs one.
    pub fn gruntas_at(&self, home: &std::path::Path, args: &[&str]) -> std::process::Command {
        let root = home.parent().unwrap();
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root)
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", &self.url)
            .env("GRUNTAS_TOKEN", format!("{TOKEN}#studio"))
            .env("GRUNTAS_DEVICE_NAME", "studio")
            .current_dir(root);
        c
    }

    /// What the server of the machine whose home is `home` does first on
    /// its host start (`add_link::learn`, `Introductions::refresh_adds`):
    /// the approval keys and the approver pins read from the registry, on
    /// the list and keys that machine holds, and what it keeps written.
    /// Then whether lock mode is on there, as its `judge` reads it.
    pub fn learn_at(&self, home: &std::path::Path) -> bool {
        self.learn_as(home, &format!("{TOKEN}#studio"))
    }

    /// `learn_at`, the machine signed in with `token`.
    fn learn_as(&self, home: &std::path::Path, token: &str) -> bool {
        let store = Keystore::new(home);
        let (key, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
        let id = key.id();
        let i = Introducer {
            api: Arc::new(
                Client::new(&self.url, token).signed_by(
                    DeviceSigner::new(
                        id,
                        SigningKey::from_secret(&*signing.secret_bytes()).unwrap(),
                    )
                    .shared(),
                ),
            ),
            keys: store.user_keys().unwrap().unwrap(),
            chain: store.device_list().unwrap().unwrap(),
            entries: Vec::new(),
            device: id,
            key,
            signing,
            keep: None,
            home: None,
        };
        add_link::learn(
            &i,
            &self.person,
            &Adding {
                sessions: home.join("sessions"),
                home: home.to_path_buf(),
            },
        )
        .unwrap();
        add_link::Kept::read(home).unwrap().locks.on()
    }

    /// `learn_at` on machine `n`, holding the list and the person's keys
    /// as the machines hold them now: whether lock mode is on there.
    pub fn learn_on(&self, n: usize) -> bool {
        let store = Keystore::new(&self.homes[n]);
        {
            let l = self.list.lock().unwrap();
            store
                .save_user_keys(
                    &UserKeys::new(l.2.clone(), self.links.lock().unwrap().clone()).unwrap(),
                )
                .unwrap();
            store.save_device_list(&l.1).unwrap();
        }
        self.learn_as(&self.homes[n], &self.machines[n].key)
    }

    /// Machine `n` carries `removed`'s open locks, as `gruntas machines
    /// remove` does before the removal, keeping what it took under `home`.
    pub fn carry(&self, n: usize, home: &std::path::Path, removed: DeviceId) {
        let (chain, keys) = self.list();
        let api = self.machines[n].client(&self.url);
        let w = add_link::Writer {
            api: &api,
            person: &self.person,
            keys: &keys,
            chain: &chain,
            device: self.machines[n].id(),
            signing: &self.machines[n].sk(),
        };
        add_link::carry_locks(&w, home, &removed).unwrap();
    }

    /// Lock mode as a machine that never read a record before reads the
    /// one the registry serves now.
    pub fn locked_afresh(&self) -> bool {
        let (chain, keys) = self.list();
        let record =
            add_link::read_record(&self.machines[0].client(&self.url), &self.person, &keys)
                .unwrap();
        let mut locks = Locks::default();
        locks.take(
            &self.person,
            &chain,
            &record.verified(&self.person, &chain).locks,
        );
        locks.on()
    }

    /// The browser's approval key, published again at the next revision:
    /// `key` in place of the one before.
    pub fn republish(&self, key: &ApprovalKey, revision: u64) {
        let (chain, keys) = self.list();
        let published =
            approval::publish(&self.person, &self.browser.id(), &self.browser.sk(), key).unwrap();
        let record = ApprovalKeys::default().with(published, &chain);
        let sealed = seal_record(
            &record,
            &self.person,
            revision,
            &self.browser.id(),
            &self.browser.sk(),
            &keys,
            chain.generation(),
        )
        .unwrap();
        Registry(&self.browser.client(&self.url))
            .put(RecordKind::ApprovalKeys, &sealed, revision, revision - 1)
            .unwrap();
    }

    /// Machine `n` pins the browser's key `key` at its terminal, for
    /// `person`, and publishes it.
    pub fn pin(&self, n: usize, key: &ApprovalKey, person: &str) {
        let (chain, keys) = self.list();
        let published =
            approval::publish(&self.person, &self.browser.id(), &self.browser.sk(), key).unwrap();
        let listed = ApprovalKeys::default()
            .with(published, &chain)
            .listed(&self.person, &chain)
            .remove(0);
        let pin = add_machine::pin(
            person,
            &self.machines[n].id(),
            &self.machines[n].sk(),
            &listed,
            PinWitness::Terminal(AtTerminal::confirm(true, true, false).unwrap()),
        )
        .unwrap();
        self.publish(
            n,
            &Record {
                pins: vec![pin],
                locks: Vec::new(),
            },
            &chain,
            &keys,
        );
    }

    /// `device` taken off the list by the laptop, the user key rotated, as
    /// `gruntas machines remove` does; the person's machines hold the list
    /// after.
    pub fn remove(&self, device: DeviceId) {
        let mut l = self.list.lock().unwrap();
        let gone =
            l.0.devices()
                .iter()
                .find(|d| d.id() == device)
                .unwrap()
                .clone();
        let (next, batch) =
            l.0.batch(
                &l.2,
                vec![Change::Remove(Subject::of(&gone))],
                self.machines[0].id(),
                &self.machines[0].sk(),
                now(),
            )
            .unwrap();
        self.machines[0]
            .client(&self.url)
            .append_device_list(&post_of(&batch))
            .unwrap();
        let mut entries = l.1.clone();
        entries.extend(batch.entries.iter().cloned());
        *l = (next, entries, batch.newest.clone());
        self.links
            .lock()
            .unwrap()
            .extend(batch.links.iter().cloned());
    }

    /// The list as it was after its first `n` entries: what a registry
    /// rolling it back serves.
    pub fn rolled_back(&self, n: usize) -> Chain {
        Chain::verify(&self.list.lock().unwrap().1[..n], None).unwrap()
    }

    pub fn set_remote(&self, n: usize, level: &str) {
        std::fs::write(
            self.homes[n].join(gruntas_api::home::CONFIG),
            format!(r#"{{"remote":"{level}"}}"#),
        )
        .unwrap();
    }

    pub fn adding(&self, n: usize) -> Adding {
        Adding {
            sessions: self.homes[n].join("sessions"),
            home: self.homes[n].clone(),
        }
    }

    /// Machine `n`'s server, as its daemon builds it: the list read from
    /// what the person's machines hold now, and kept there once it grows.
    pub fn host(&self, n: usize) -> Arc<Introductions> {
        self.host_waiting(n, Duration::from_secs(20))
    }

    /// As `host`, waiting at most `wait` on B.
    pub fn host_waiting(&self, n: usize, wait: Duration) -> Arc<Introductions> {
        let (url, list, key, links) = (
            self.url.clone(),
            self.list.clone(),
            self.machines[n].key.clone(),
            self.links.clone(),
        );
        let (device, signing) = (self.machines[n].device, self.machines[n].signing);
        let home = self.adding(n).home;
        let build = move || {
            let (chain, entries, user) = list.lock().unwrap().clone();
            let id = DeviceKey::from_secret(&device).unwrap().id();
            let kept = list.clone();
            let keep: gruntas_harness::sync::introduce::Keep =
                Box::new(move |entries: &[SignedEntry]| {
                    let chain = Chain::verify(entries, None).map_err(|e| e.0)?;
                    let mut l = kept.lock().unwrap();
                    (l.0, l.1) = (chain, entries.to_vec());
                    Ok(())
                });
            Ok(Introducer {
                api: Arc::new(Client::new(&url, &key).signed_by(
                    DeviceSigner::new(id, SigningKey::from_secret(&signing).unwrap()).shared(),
                )),
                keys: UserKeys::new(user, links.lock().unwrap().clone()).unwrap(),
                chain,
                entries,
                device: id,
                key: DeviceKey::from_secret(&device).unwrap(),
                signing: SigningKey::from_secret(&signing).unwrap(),
                keep: Some(keep),
                home: Some(home.clone()),
            })
        };
        Introductions::with_timing(
            Box::new(build),
            Timing {
                poll: Duration::from_millis(20),
                wait,
            },
        )
    }

    /// Machine `n`'s presence refresh: what it carries handed out as the
    /// daemon's refresh hands it (`add_link::route`), the orders to its
    /// server; the rest, the host's commands, returned.
    pub fn deliver(
        &self,
        n: usize,
        host: &Arc<Introductions>,
    ) -> Vec<gruntas_api::sync::DeliveredCommand> {
        let put = self.machines[n]
            .client(&self.url)
            .put_presence(b"host", 30)
            .unwrap();
        self.delivered.lock().unwrap()[n].extend(put.commands.iter().cloned());
        let (chain, keys) = self.list();
        add_link::route(
            put.commands,
            &self.machines[n].id(),
            &keys,
            &chain,
            Some(host),
            Some(self.adding(n)),
        )
    }

    /// A hostile registry's replay: every order machine `n` was ever
    /// delivered, delivered to `host` again, though answered.
    pub fn replay(&self, n: usize, host: &Arc<Introductions>) {
        let again = self.delivered.lock().unwrap()[n].clone();
        let (chain, keys) = self.list();
        add_link::route(
            again,
            &self.machines[n].id(),
            &keys,
            &chain,
            Some(host),
            Some(self.adding(n)),
        );
    }

    /// The ids of the commands waiting for machine `n` now.
    pub fn waiting(&self, n: usize) -> Vec<String> {
        self.machines[n]
            .client(&self.url)
            .put_presence(b"host", 30)
            .unwrap()
            .commands
            .into_iter()
            .map(|d| d.id.to_ascii_lowercase())
            .collect()
    }

    /// A machine that runs `gruntas` with no keys: its sign-in and its
    /// keyless request, by a route it drew.
    pub fn new_machine(&self, name: &str, os: &str) -> NewMachine {
        let storage = Arc::new(MemoryStorage::new());
        let store = Keystore::with(storage.clone());
        let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
        let id = device.id();
        let auth = Client::new(&self.url, "")
            .signed_by(DeviceSigner::new(id, signing).shared())
            .start_cli_authorization(LoginAction::Login, name)
            .unwrap();
        let route = Route::generate();
        let link = Client::new(&self.url, "")
            .open_pairing_link(route.as_str(), name, os, &auth.code)
            .unwrap();
        NewMachine {
            storage,
            route: route.as_str().to_string(),
            mailbox: link.mailbox,
            sign_in: auth.code,
            slug: auth.slug,
            code: PairingCode::generate().to_string(),
            name: name.into(),
            os: os.into(),
        }
    }

    /// The person's armed click: the browser claims B's request, and its
    /// approval key will sign B's act, as the page shows it.
    pub fn approve(&self, b: &NewMachine) -> AddMachine {
        self.browser
            .client(&self.url)
            .claim_pairing_link(&b.route)
            .unwrap();
        let expires = (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(10)).to_string();
        AddMachine {
            person: self.person.clone(),
            request: b.route.clone(),
            kind: RequestKind::Machine,
            key_hash: b.key_hash(),
            name: b.name.clone(),
            os: b.os.clone(),
            expires,
        }
    }

    /// The armed click on a link a real `gruntas setup` printed: the
    /// browser claims its request, and the act names the link's key hash,
    /// with the name and OS the page shows.
    pub fn approve_link(
        &self,
        link: &gruntas_client::add_link::Fragment,
        name: &str,
        os: &str,
    ) -> AddMachine {
        self.browser
            .client(&self.url)
            .claim_pairing_link(link.route.as_str())
            .unwrap();
        let expires = (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(10)).to_string();
        AddMachine {
            person: self.person.clone(),
            request: link.route.as_str().into(),
            kind: RequestKind::Machine,
            key_hash: link.key_hash.to_string(),
            name: name.into(),
            os: os.into(),
            expires,
        }
    }

    pub fn sign(&self, act: &AddMachine) -> Approval {
        act.approve(&self.approver).unwrap()
    }

    /// The order sealed by the browser to each of `to` and sent as a host
    /// command: the ids it went under.
    pub fn order(
        &self,
        act: &AddMachine,
        approval: &Approval,
        code: &str,
        to: &[usize],
    ) -> Vec<String> {
        let (chain, keys) = self.list();
        to.iter()
            .map(|&n| {
                let id = uuid();
                let order = Order::new(
                    act.clone(),
                    approval.clone(),
                    PairingCode::parse(code).unwrap(),
                );
                let sealed = order
                    .seal(
                        &id,
                        &self.browser.id(),
                        &self.machines[n].id(),
                        &chain,
                        &keys,
                    )
                    .unwrap();
                self.browser
                    .client(&self.url)
                    .send_host_command(&self.machines[n].id().to_string(), &id, &sealed)
                    .unwrap();
                id
            })
            .collect()
    }

    /// A browser calling itself `name` paired by the code a real `gruntas
    /// machines add` on machine `n` shows, the person's yes typed
    /// (`GRUNTAS_TEST_ANSWERS=y`), its pairing carrying the fingerprint of
    /// `approver`, its approval key: the browser, listed, and what the
    /// machine said. The person's machines hold the list after.
    pub fn pair_browser(
        &self,
        n: usize,
        tag: &str,
        name: &str,
        approver: &ApprovalKey,
    ) -> (Dev, String) {
        use std::io::BufRead;
        let store = Keystore::new(&self.homes[n]);
        {
            let l = self.list.lock().unwrap();
            store
                .save_user_keys(
                    &UserKeys::new(l.2.clone(), self.links.lock().unwrap().clone()).unwrap(),
                )
                .unwrap();
            store.save_device_list(&l.1).unwrap();
        }
        let home = self.homes[n].parent().unwrap();
        let mut a = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"))
            .args(["machines", "add"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", &self.url)
            .env("GRUNTAS_TOKEN", &self.machines[n].key)
            .env("GRUNTAS_DEVICE_NAME", ["laptop", "server", "desk"][n])
            .env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL", "1")
            .env("GRUNTAS_TEST_NO_HOST_SECS", "3")
            .env("GRUNTAS_TEST_ANSWERS", "y")
            .current_dir(home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let stderr = a.stderr.take().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stderr)
                .lines()
                .map_while(Result::ok)
            {
                let _ = tx.send(line);
            }
        });
        let mut seen = String::new();
        let code = until("the code `gruntas machines add` shows", || {
            let line = rx.recv_timeout(Duration::from_millis(200)).ok()?;
            seen.push_str(&line);
            line.trim()
                .strip_prefix("Code: ")
                .map(|c| c.split_whitespace().next().unwrap().to_owned())
        });
        let code = PairingCode::parse(&code).unwrap();
        let dev = Dev::new(tag);
        let b = Client::new(&self.url, &dev.key);
        let open = until("the pairing opened", || b.find_open_pairing().ok());
        let me = NewDevice {
            kind: Kind::Browser,
            device: dev.dk().public(),
            signing: dev.sk().public(),
            name: name.into(),
            os: "Linux".into(),
        };
        let a_id = DeviceId::parse(&open.initiator_device.id).unwrap();
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: self.person.clone(),
            a_device: a_id,
            b_device: dev.id(),
            b_kind: Kind::Browser,
        };
        let fp: [u8; 16] = gruntas_client::e2e::unhex(&approver.fingerprint())
            .unwrap()
            .try_into()
            .unwrap();
        let (pb, hello) =
            gruntas_client::pairing::PairB::start_with_approval(binding, code, me.clone(), fp)
                .unwrap();
        b.pairing_step(PairingStep::Join, &hello).unwrap();
        let field = |f: fn(&Pairing) -> &String| {
            until("A's step", || {
                b.show_pairing(&open.id)
                    .ok()
                    .filter(|p| !f(p).is_empty())
                    .map(|p| gruntas_client::e2e::unhex(f(&p)).unwrap())
            })
        };
        let (await_reply, confirm) = pb.receive_spake(&field(|p| &p.initiator_message)).unwrap();
        b.pairing_step(PairingStep::Confirmation, &confirm).unwrap();
        let received = await_reply
            .receive_reply(&field(|p| &p.sealed_reply))
            .unwrap();
        gruntas_client::pairing_payload::check(received.payload(), a_id, &me, &dev.dk()).unwrap();
        let (_, ack) = received.acknowledge();
        b.pairing_step(PairingStep::Acknowledgement, &ack).unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        while a.try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "`gruntas machines add` never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
        let out = a.wait_with_output().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        seen.extend(rx.try_iter().map(|l| format!("\n{l}")));
        assert!(out.status.success(), "{seen}");
        // The list as the registry now serves it, held by every machine.
        let served = self.machines[0]
            .client(&self.url)
            .device_list_all()
            .unwrap();
        let entries: Vec<SignedEntry> = served
            .entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    gruntas_client::e2e::unhex(&e.entry).unwrap(),
                    &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
                )
                .unwrap()
            })
            .collect();
        let chain = Chain::verify(&entries, None).unwrap();
        assert!(
            chain
                .devices()
                .iter()
                .any(|d| d.id() == dev.id() && d.kind == Kind::Browser),
            "the browser is listed"
        );
        {
            let mut l = self.list.lock().unwrap();
            (l.0, l.1) = (chain, entries);
        }
        dev.client(&self.url).claim_key_device().unwrap();
        (dev, seen)
    }

    /// The person's approval keys published again at `revision` by
    /// `by`: each browser's own, as `keys` pairs them.
    pub fn publish_approval_keys(&self, by: &Dev, keys: &[(&Dev, &ApprovalKey)], revision: u64) {
        let (chain, user) = self.list();
        let record = keys.iter().fold(ApprovalKeys::default(), |r, (d, k)| {
            r.with(
                approval::publish(&self.person, &d.id(), &d.sk(), k).unwrap(),
                &chain,
            )
        });
        let sealed = seal_record(
            &record,
            &self.person,
            revision,
            &by.id(),
            &by.sk(),
            &user,
            chain.generation(),
        )
        .unwrap();
        Registry(&by.client(&self.url))
            .put(RecordKind::ApprovalKeys, &sealed, revision, revision - 1)
            .unwrap();
    }

    /// `approve`, by the browser `by`.
    pub fn approve_by(&self, by: &Dev, b: &NewMachine) -> AddMachine {
        by.client(&self.url).claim_pairing_link(&b.route).unwrap();
        let expires = (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(10)).to_string();
        AddMachine {
            person: self.person.clone(),
            request: b.route.clone(),
            kind: RequestKind::Machine,
            key_hash: b.key_hash(),
            name: b.name.clone(),
            os: b.os.clone(),
            expires,
        }
    }

    /// `order`, sealed and sent by the browser `by`.
    pub fn order_by(
        &self,
        by: &Dev,
        act: &AddMachine,
        approval: &Approval,
        code: &str,
        to: &[usize],
    ) -> Vec<String> {
        let (chain, keys) = self.list();
        to.iter()
            .map(|&n| {
                let id = uuid();
                let order = Order::new(
                    act.clone(),
                    approval.clone(),
                    PairingCode::parse(code).unwrap(),
                );
                let sealed = order
                    .seal(&id, &by.id(), &self.machines[n].id(), &chain, &keys)
                    .unwrap();
                by.client(&self.url)
                    .send_host_command(&self.machines[n].id().to_string(), &id, &sealed)
                    .unwrap();
                id
            })
            .collect()
    }

    /// A raw call to the stand-in's own routes.
    pub fn stand_in(&self, method: &str, path: &str) {
        use std::io::{Read, Write};
        let mut conn = std::net::TcpStream::connect(self.registry.addr()).unwrap();
        write!(
            conn,
            "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 2"), "{answer}");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for h in &self.homes {
            let _ = std::fs::remove_dir_all(h.parent().unwrap());
        }
    }
}

/// An error the registry could have answered, as B reads its mailbox.
fn refused(code: &str) -> Error {
    Error {
        status: 404,
        body: [("error".to_string(), serde_json::Value::String(code.into()))]
            .into_iter()
            .collect(),
    }
}

pub fn uuid() -> String {
    let h = hex(&gruntas_client::e2e::random::<16>());
    format!(
        "{}-{}-4{}-8{}-{}",
        &h[..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

/// The new machine (B), as far as these tests play it: B04 builds it.
pub struct NewMachine {
    storage: Arc<MemoryStorage>,
    pub route: String,
    pub mailbox: String,
    /// Its keyless sign-in's code and slug.
    pub sign_in: String,
    slug: String,
    pub code: String,
    pub name: String,
    pub os: String,
}

struct LinkMail {
    client: Client,
    mailbox: String,
}

impl Mailbox for LinkMail {
    fn step(&self, step: PairingStep, message: &[u8]) -> Result<(), Error> {
        self.client
            .pairing_mailbox_step(&self.mailbox, step, message)
    }
    fn read(&self) -> Result<Pairing, Error> {
        self.client
            .pairing_mailbox(&self.mailbox)?
            .pairing
            .map(|p| p.pairing)
            .ok_or_else(|| refused("pairing_gone"))
    }
    fn end(&self) {
        let _ = self.client.end_pairing_mailbox(&self.mailbox);
    }
    fn claim_device(&self) -> Result<(), Error> {
        Ok(())
    }
    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

impl NewMachine {
    fn store(&self) -> Keystore {
        Keystore::with(self.storage.clone())
    }

    pub fn id(&self) -> DeviceId {
        self.store().device_key().unwrap().id()
    }

    pub fn key_hash(&self) -> String {
        let store = self.store();
        add_machine::key_hash(
            &store.device_key().unwrap().public(),
            &store.signing_key().unwrap().public(),
        )
        .to_string()
    }

    /// The pairing a machine opened for B's request, as B reads it in its
    /// mailbox: `no_pairing` before one, `pairing_gone` once it ended.
    pub fn pairing(&self, url: &str) -> Result<Pairing, Error> {
        let p = Client::new(url, "")
            .pairing_mailbox(&self.mailbox)?
            .pairing
            .ok_or_else(|| refused("no_pairing"))?
            .pairing;
        if p.state == "dead" {
            Err(refused("pairing_gone"))
        } else {
            Ok(p)
        }
    }

    /// B waits for the pairing, then runs its side with its own code.
    pub fn join(&self, url: &str) -> std::thread::JoinHandle<Result<Joined, JoinFailed>> {
        self.join_with(url, &self.code.clone(), &self.name.clone())
    }

    /// As `join`, typing `code` and saying `name`.
    pub fn join_with(
        &self,
        url: &str,
        code: &str,
        name: &str,
    ) -> std::thread::JoinHandle<Result<Joined, JoinFailed>> {
        let (url, storage, mailbox, code, name, os) = (
            url.to_string(),
            self.storage.clone(),
            self.mailbox.clone(),
            code.to_string(),
            name.to_string(),
            self.os.clone(),
        );
        std::thread::spawn(move || {
            let client = Client::new(&url, "");
            let p = until("a machine opened the pairing", || {
                client
                    .pairing_mailbox(&mailbox)
                    .ok()
                    .and_then(|m| m.pairing)
            });
            let store = Keystore::with(storage);
            let device = store.device_key().unwrap();
            let signing = store.signing_key().unwrap();
            let me = NewDevice {
                kind: Kind::Device,
                device: device.public(),
                signing: signing.public(),
                name,
                os,
            };
            let binding = Binding {
                kind: PeerKind::SamePersonDevice,
                user_id: p.user_id.clone(),
                a_device: DeviceId::parse(&p.pairing.initiator_device.id).unwrap(),
                b_device: device.id(),
                b_kind: Kind::Device,
            };
            let mail = LinkMail { client, mailbox };
            pairing_join::join(
                &mail,
                &store,
                &device,
                binding,
                PairingCode::parse(&code).unwrap(),
                me,
                &pairing_join::Timing {
                    poll: Duration::from_millis(20),
                    ..Default::default()
                },
                &|_, _, _| Ok(()),
            )
        })
    }

    fn signed(&self, url: &str) -> Client {
        let store = self.store();
        let device = store.device_key().unwrap();
        Client::new(url, "")
            .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared())
    }

    /// B's key, once its sign-in is approved.
    pub fn collect(&self, url: &str) -> String {
        until("B's sign-in approved", || self.collect_now(url))
    }

    /// What collecting its sign-in answers now, as this machine.
    pub fn collect_answer(&self, url: &str) -> Result<String, Error> {
        self.signed(url)
            .collect_cli_authorization(&self.slug)
            .map(|a| a.state)
    }

    /// B's key if its sign-in is approved for it now.
    pub fn collect_now(&self, url: &str) -> Option<String> {
        self.signed(url)
            .collect_cli_authorization(&self.slug)
            .ok()
            .filter(|a| a.state == "approved" && !a.token.is_empty())
            .map(|a| a.token)
    }
}

pub const WAIT: Duration = Duration::from_secs(60);

pub fn os_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

/// A new machine's home for B04's real `gruntas setup`: the fake `claude`
/// signed in with the gruntas plugin current, the server declined, and a
/// browser opener that only notes the page (as `new_machine_join.rs`).
pub struct SetupHome {
    root: PathBuf,
}

impl SetupHome {
    pub fn new(name: &str) -> SetupHome {
        let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("b03-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home/.gruntas", "bin", "home/.claude"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(
            root.join("home/.gruntas/config.json"),
            "{\"server\": {\"declined\": true}}\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../gruntas-harness/tests/fixtures/claude/fake-claude"),
            root.join("bin/claude"),
        )
        .unwrap();
        std::fs::write(root.join("home/.claude/fake-login"), "").unwrap();
        super::plugins::install_current(&root.join("home"));
        for opener in ["open", "xdg-open"] {
            let stub = root.join("bin").join(opener);
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\necho \"$1\" >> {}\n",
                    root.join("opened.log").display()
                ),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        SetupHome {
            root: root.canonicalize().unwrap(),
        }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    pub fn setup(&self, api: &str) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(["setup"])
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", self.home())
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            .env("DISPLAY", ":99")
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", api)
            .env("GRUNTAS_DEVICE_NAME", "studio")
            .env(
                "GRUNTAS_TAILSCALE_SOCKET",
                self.root.join("no-tailscale.sock"),
            )
            .env("GRUNTAS_TEST_ADD_LINK_POLL_MS", "100")
            .env("GRUNTAS_TEST_ROOT", "0")
            .env("GRUNTAS_TEST_CONTAINER", "0")
            .current_dir(&self.root);
        c
    }

    /// `gruntas <args>` on another of the person's machines (A), as an
    /// agent there with no one watching runs it (a harness marker, no
    /// terminal, no session registered): a home of its own with no keys,
    /// and `ssh` the fake one, which reaches this home (B) as a login there
    /// and logs what it was given to `ssh.log`.
    pub fn agent_on_a(&self, api: &str, args: &[&str]) -> std::process::Command {
        let a = self.root.join("a");
        let bin = a.join("bin");
        std::fs::create_dir_all(a.join("home/.gruntas")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let _ = std::os::unix::fs::symlink(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/setup/fake-ssh"),
            bin.join("ssh"),
        );
        // macOS keeps a socket's path within 104 bytes.
        let run = std::env::temp_dir().join(format!(
            "b10-{}-{}",
            std::process::id(),
            hex(&gruntas_client::e2e::random::<3>())
        ));
        std::fs::create_dir_all(&run).unwrap();
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_gruntas"));
        c.args(args)
            .env_clear()
            .env(
                "PATH",
                format!(
                    "{}:{}:/usr/bin:/bin",
                    bin.display(),
                    self.root.join("bin").display()
                ),
            )
            .env("HOME", a.join("home"))
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            .env("CLAUDECODE", "1")
            .env("XDG_RUNTIME_DIR", &run)
            .env("GRUNTAS_NO_UPDATE_CHECK", "1")
            .env("GRUNTAS_API_URL", api)
            .env("GRUNTAS_TEST_VERSION", "2026.12.14")
            .env(
                "GRUNTAS_TAILSCALE_SOCKET",
                self.root.join("no-tailscale.sock"),
            )
            .env("GRUNTAS_TEST_ADD_LINK_POLL_MS", "100")
            .env("GRUNTAS_TEST_ROOT", "0")
            .env("GRUNTAS_TEST_CONTAINER", "0")
            .env("FAKE_SSH_LOG", self.root.join("ssh.log"))
            .env("FAKE_SSH_REMOTE_HOME", self.home())
            .env("FAKE_SSH_REMOTE_NAME", "studio")
            .stdin(std::process::Stdio::null())
            .current_dir(&self.root);
        c
    }

    /// gruntas's home on A, the machine `agent_on_a` runs on.
    pub fn a_home(&self) -> PathBuf {
        let home = self.root.join("a/home/.gruntas");
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    /// What the fake ssh was given, each run.
    pub fn ssh_log(&self) -> String {
        std::fs::read_to_string(self.root.join("ssh.log")).unwrap_or_default()
    }

    /// Forgets what the fake ssh was given.
    pub fn forget_ssh(&self) {
        let _ = std::fs::remove_file(self.root.join("ssh.log"));
    }

    pub fn keys(&self) -> Keystore {
        Keystore::new(&self.home().join(".gruntas"))
    }

    pub fn signed_in(&self) -> bool {
        std::fs::read_to_string(self.home().join(".gruntas/credentials.json"))
            .is_ok_and(|c| c.contains("token"))
    }

    /// The link the screen shows, once its line is whole.
    pub fn link_on(&self, t: &super::pty::Pty) -> String {
        t.wait_for("https://gruntas.com/add#", WAIT)
            .expect("the link is printed");
        std::thread::sleep(Duration::from_millis(300));
        let text = t.text();
        let at = text.find("https://gruntas.com/add#").unwrap();
        text[at..].split_whitespace().next().unwrap().to_owned()
    }
}

impl Drop for SetupHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
