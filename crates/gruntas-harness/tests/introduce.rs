//! A new machine signs in and a host answers it (R-EASE-5, R-EASE-6, D6),
//! both sides in this process against the stand-in registry: B asks for a
//! pairing and waits; A's host reads the request in its presence refresh,
//! opens the pairing and shows the code beside the request's name and OS;
//! B types it; and once the code's checks pass, A adds B with no question
//! (D5, R-ONB-13). Two hosts open one pairing between them, a wrong code
//! adds nothing, a confirmation naming another machine than the one shown
//! aborts, a request that can't be shown opens nothing, and a request is
//! taken up once.

use gruntas_api::sync::{DeliveredPairingRequest, ListPost, Pairing, PairingStep};
use gruntas_api::{Client, Error};
use gruntas_client::device_chain::{Chain, Change, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{DeviceId, DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::keystore::{Keystore, MemoryStorage};
use gruntas_client::pairing::{Binding, NewDevice, PairingCode, PeerKind};
use gruntas_client::pairing_join::{self, JoinFailed, Mailbox};
use gruntas_client::protocol::{OfferStage, PairingOffer};
use gruntas_client::user_key::{UserKey, UserKeys};
use gruntas_harness::sync::introduce::{Introducer, Introductions, Timing};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

const TOKEN: &str = "krowk_sk_introduce";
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

    fn signing(&self) -> SigningKey {
        SigningKey::from_secret(&self.signing).unwrap()
    }

    fn subject(&self, name: &str) -> Subject {
        Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "Linux".into(),
            device: self.device.public(),
            signing: self.signing().public(),
        }
    }

    fn client(&self, url: &str) -> Client {
        Client::new(url, &self.key)
            .signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
    }
}

/// The person: the registry, two listed machines (each a host), and what
/// each needs to answer a request.
struct Person {
    _registry: gruntas_devregistry::Running,
    url: String,
    hosts: [Machine; 2],
    user: UserKey,
    chain: Chain,
    entries: Vec<SignedEntry>,
}

fn person() -> Person {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let url = format!("{}/v1", registry.url());
    let hosts = [Machine::new("a"), Machine::new("c")];
    let (chain, start) =
        Chain::start(hosts[0].subject("desktop"), &hosts[0].signing(), None, T0).unwrap();
    let user = start.newest.clone();
    let post = |b: &gruntas_client::device_chain::Batch, to: &Machine| ListPost {
        entries: b
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect(),
        links: Vec::new(),
        wraps: vec![(
            to.device.id().to_string(),
            hex(&user.wrap_to(&to.device.public()).unwrap()),
        )],
        start_over: false,
    };
    hosts[0]
        .client(&url)
        .init_device_list(&post(&start, &hosts[0]))
        .unwrap();
    let (chain, added) = chain
        .batch(
            &user,
            vec![Change::Add(hosts[1].subject("server"))],
            hosts[0].device.id(),
            &hosts[0].signing(),
            T0 + 1,
        )
        .unwrap();
    hosts[0]
        .client(&url)
        .append_device_list(&post(&added, &hosts[1]))
        .unwrap();
    hosts[1].client(&url).claim_key_device().unwrap();
    let entries = start
        .entries
        .iter()
        .chain(added.entries.iter())
        .cloned()
        .collect();
    Person {
        url,
        _registry: registry,
        hosts,
        user,
        chain,
        entries,
    }
}

impl Person {
    /// The host `n`'s answer to requests, as the daemon builds it.
    fn introductions(&self, n: usize) -> Arc<Introductions> {
        self.introductions_at(n, None)
    }

    /// `introductions`, lock mode kept under gruntas's home `home`.
    fn introductions_at(&self, n: usize, home: Option<std::path::PathBuf>) -> Arc<Introductions> {
        let (url, user, chain, entries) = (
            self.url.clone(),
            self.user.clone(),
            self.chain.clone(),
            self.entries.clone(),
        );
        let me = &self.hosts[n];
        let (device, signing, key, device_key) = (
            me.device.id(),
            me.signing,
            me.key.clone(),
            *me.device.secret_bytes(),
        );
        let build = move || {
            Ok(Introducer {
                api: Arc::new(Client::new(&url, &key).signed_by(
                    DeviceSigner::new(device, SigningKey::from_secret(&signing).unwrap()).shared(),
                )),
                keys: UserKeys::new(user.clone(), []).unwrap(),
                chain: chain.clone(),
                entries: entries.clone(),
                device,
                key: gruntas_client::e2e::DeviceKey::from_secret(&device_key).unwrap(),
                signing: SigningKey::from_secret(&signing).unwrap(),
                keep: None,
                home: home.clone(),
            })
        };
        Introductions::with_timing(
            Box::new(build),
            Timing {
                poll: Duration::from_millis(20),
                wait: Duration::from_secs(30),
            },
        )
    }

    /// A host's presence refresh, and what it carries.
    fn requests(&self, n: usize) -> Vec<DeliveredPairingRequest> {
        self.hosts[n]
            .client(&self.url)
            .put_presence(b"host", 30)
            .unwrap()
            .pairing_requests
    }
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn stage(i: &Introductions, want: OfferStage) -> PairingOffer {
    until(&format!("{want:?}"), || {
        i.offer().filter(|o| o.stage == want)
    })
}

struct Mail {
    client: Client,
    id: String,
}

impl Mailbox for Mail {
    fn step(&self, step: PairingStep, message: &[u8]) -> Result<(), Error> {
        self.client.pairing_step(step, message).map(|_| ())
    }
    fn read(&self) -> Result<Pairing, Error> {
        self.client.show_pairing(&self.id)
    }
    fn end(&self) {
        let _ = self.client.end_pairing();
    }
    fn claim_device(&self) -> Result<(), Error> {
        self.client.claim_key_device().map(|_| ())
    }
    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// The new machine, signed in as the person, joining with `typed`.
fn join(
    p: &Person,
    name: &str,
    typed: &str,
) -> std::thread::JoinHandle<Result<pairing_join::Joined, JoinFailed>> {
    join_locking(p, name, typed, Arc::default())
}

/// `join`, saying into `locked` whether the lock records A's reply carried
/// turn lock mode on for a machine that held none (`Locks::take`).
fn join_locking(
    p: &Person,
    name: &str,
    typed: &str,
    locked: Arc<std::sync::Mutex<Option<bool>>>,
) -> std::thread::JoinHandle<Result<pairing_join::Joined, JoinFailed>> {
    let (url, name, typed) = (p.url.clone(), name.to_string(), typed.to_string());
    std::thread::spawn(move || {
        let b = Machine::new("b");
        let client = Client::new(&url, &b.key);
        let open = client.find_open_pairing().unwrap();
        let user = client.verify_key().unwrap().user_id;
        let store = Keystore::with(Arc::new(MemoryStorage::new()));
        let device = store.device_key().unwrap();
        let signing = store.signing_key().unwrap();
        let me = NewDevice {
            kind: Kind::Device,
            device: device.public(),
            signing: signing.public(),
            name,
            os: "Linux".into(),
        };
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: user,
            a_device: DeviceId::parse(&open.initiator_device.id).unwrap(),
            b_device: device.id(),
            b_kind: Kind::Device,
        };
        let mail = Mail {
            client: client.signed_by(DeviceSigner::new(device.id(), signing).shared()),
            id: open.id,
        };
        let keep =
            |person: &str, chain: &Chain, carried: &[gruntas_client::add_machine::LockMode]| {
                let mut fresh = gruntas_client::add_machine::Locks::default();
                fresh.take(person, chain, carried);
                *locked.lock().unwrap() = Some(fresh.on());
                Ok(())
            };
        pairing_join::join(
            &mail,
            &store,
            &device,
            binding,
            PairingCode::parse(&typed).unwrap(),
            me,
            &pairing_join::Timing {
                poll: Duration::from_millis(20),
                ..Default::default()
            },
            &keep,
        )
    })
}

fn listed(p: &Person) -> Vec<String> {
    let list = p.hosts[0].client(&p.url).device_list_all().unwrap();
    list.entries.iter().map(|e| e.entry.clone()).collect()
}

/// R-EASE-5, R-ONB-13: B signs in and asks; A's host reads the request in
/// its presence refresh, opens the pairing and shows the code beside the
/// request's name and OS; B types it; once its checks pass, B is added with
/// nothing asked.
#[test]
fn r_ease_5_a_host_opens_the_pairing_and_a_typed_code_adds_the_new_machine() {
    let p = person();
    let host = p.introductions(0);
    assert!(host.offer().is_none(), "nothing before a request");
    let b = Client::new(&p.url, &Machine::new("b").key);
    b.request_pairing("laptop", "Linux").unwrap();

    host.deliver(&p.requests(0));
    let waiting = stage(&host, OfferStage::Waiting);
    assert_eq!(
        (waiting.name.as_str(), waiting.os.as_str()),
        ("laptop", "Linux"),
        "the code is shown beside the request's name and OS: {waiting:?}"
    );
    assert_eq!(waiting.code.len(), 9, "XXXX-XXXX");
    assert!(
        !host.answer(&waiting.pairing, true),
        "nothing is asked, so a yes is refused"
    );

    let before = listed(&p).len();
    let joining = join(&p, "laptop", &waiting.code);
    let joined = joining.join().unwrap().unwrap();
    assert_eq!(joined.name, "laptop");
    let added = stage(&host, OfferStage::Added);
    assert_eq!(added.name, "laptop");
    assert_eq!(listed(&p).len(), before + 1, "B is on the device list");
    assert!(!host.answer(&waiting.pairing, true), "never asked");
    // The request is answered: no host hears of it again.
    assert!(p.requests(0).is_empty() && p.requests(1).is_empty());
}

/// R-EASE-6: two hosts online, one pairing: the registry's one-pairing rule
/// decides, and the other leaves it be.
#[test]
fn r_ease_6_two_hosts_online_open_exactly_one_pairing() {
    let p = person();
    let (a, c) = (p.introductions(0), p.introductions(1));
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("desk", "Linux")
        .unwrap();
    let (for_a, for_c) = (p.requests(0), p.requests(1));
    assert_eq!(for_a.len(), 1);
    std::thread::scope(|s| {
        s.spawn(|| a.deliver(&for_a));
        s.spawn(|| c.deliver(&for_c));
    });
    // Both ran; one opened, the other found it open and shows nothing.
    until("one host with a code", || {
        (a.offer().is_some() || c.offer().is_some()).then_some(())
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        [a.offer().is_some(), c.offer().is_some()]
            .iter()
            .filter(|x| **x)
            .count(),
        1
    );
}

/// A wrong code ends the pairing and asks nobody anything; nothing is added,
/// and the request is not taken up again by the host that ran it.
#[test]
fn a_wrong_code_asks_nothing_and_adds_nothing() {
    let p = person();
    let host = p.introductions(0);
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("desk", "Linux")
        .unwrap();
    let carried = p.requests(0);
    host.deliver(&carried);
    let waiting = stage(&host, OfferStage::Waiting);
    let wrong = if waiting.code.starts_with('K') {
        "7777-7777"
    } else {
        "KKKK-KKKK"
    };
    let before = listed(&p).len();
    let joining = join(&p, "laptop", wrong);
    let failed = stage(&host, OfferStage::Failed);
    assert!(
        failed.note.contains("confirmation did not check"),
        "{failed:?}"
    );
    assert!(joining.join().unwrap().is_err());
    assert_eq!(listed(&p).len(), before);
    assert!(
        failed.name.is_empty() && failed.code.is_empty(),
        "no name, no code left: {failed:?}"
    );
    // The same request again: taken up once.
    host.deliver(&carried);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(host.offer().map(|o| o.stage), Some(OfferStage::Failed));
}

/// R-ONB-13: the right code typed by a machine whose name the confirmation
/// covers as other than the one shown aborts, says why, and adds nothing.
#[test]
fn a_confirmation_naming_another_machine_aborts() {
    let p = person();
    let host = p.introductions(0);
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("studio", "Linux")
        .unwrap();
    host.deliver(&p.requests(0));
    let waiting = stage(&host, OfferStage::Waiting);
    let before = listed(&p).len();
    let joining = join(&p, "laptop", &waiting.code);
    assert_eq!(
        stage(&host, OfferStage::Failed).note,
        "Pairing stopped: the machine that typed the code isn't 'studio (Linux)'. Nothing was added."
    );
    assert!(joining.join().unwrap().is_err());
    assert_eq!(listed(&p).len(), before);
}

/// R-ONB-13: a request under a name a notifier could read as an option is
/// shown nowhere and opens nothing. (The registry refuses invisible and
/// control characters itself; `pairing_code::fits` holds them off too.)
/// A name that reads like a listed device's is no refusal since
/// Onboarding A's D4: it is shown, and the new machine is signed on with
/// a suffix.
#[test]
fn a_request_that_cannot_be_shown_opens_nothing() {
    let p = person();
    let host = p.introductions(0);
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("-desk", "Linux")
        .unwrap();
    host.deliver(&p.requests(0));
    let failed = stage(&host, OfferStage::Failed);
    assert!(
        failed.code.is_empty()
            && failed.name.is_empty()
            && failed.note.contains("nothing was opened"),
        "{failed:?}"
    );
    assert!(
        Client::new(&p.url, &Machine::new("b").key)
            .find_open_pairing()
            .is_err(),
        "no pairing opened"
    );
}

/// Onboarding A's D4: a request under a name that reads like a listed
/// device's is shown and opens a pairing; the new machine is signed on
/// with a suffix (`first_run`'s `r_onb2_7_a_name_clash_gets_a_suffix…`).
#[test]
fn a_request_under_a_listed_name_is_shown() {
    let p = person();
    let host = p.introductions(0);
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("Desktop", "Linux")
        .unwrap();
    host.deliver(&p.requests(0));
    let shown = stage(&host, OfferStage::Waiting);
    assert_eq!(shown.name, "Desktop", "{shown:?}");
}

/// To-do 10619423892 (D9; its review's m1): a host that holds lock mode
/// carries its lock in the reply of a pairing it opened on a request, as a
/// code lock mode allows (`introduce::sign_on`, shared with an add by
/// link): the new machine takes it and is locked from its first start.
#[test]
fn lc_a_locked_host_carries_its_lock_on_a_requested_pairing() {
    use gruntas_client::add_machine::{AtTerminal, Locks};
    use gruntas_harness::sync::add_link;
    let p = person();
    let home = std::env::temp_dir().join(format!("gruntas-introduce-lc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let a = &p.hosts[0];
    let person = a.client(&p.url).user_id().unwrap();
    let lock = Locks::default()
        .lock(
            &person,
            jiff::Timestamp::now(),
            &a.device.id(),
            &a.signing(),
            AtTerminal::confirm(true, true, false).unwrap(),
        )
        .unwrap();
    let mut kept = add_link::Kept::default();
    kept.record.locks.push(lock.clone());
    kept.locks.take(&person, &p.chain, &[lock]);
    kept.write(&home).unwrap();

    let host = p.introductions_at(0, Some(home.clone()));
    Client::new(&p.url, &Machine::new("b").key)
        .request_pairing("laptop", "Linux")
        .unwrap();
    host.deliver(&p.requests(0));
    let waiting = stage(&host, OfferStage::Waiting);
    let locked = Arc::default();
    join_locking(&p, "laptop", &waiting.code, Arc::clone(&locked))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(
        *locked.lock().unwrap(),
        Some(true),
        "the reply carried the host's lock"
    );
    let _ = std::fs::remove_dir_all(&home);
}
