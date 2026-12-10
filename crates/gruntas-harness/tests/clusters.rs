//! The clusters train's acceptance tests (the clusters spec), landed
//! pending by its contract ticket, CL01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies; editing another ticket's test is a deviation its PR names.
//!
//! The seams are the spec's Testing decisions: two people with two homes
//! each against one stand-in registry (gruntas-devregistry, whose
//! `clusters.rs` serves the people list and cluster records), driven
//! through `gruntas_api::clusters`; placement's pure function
//! (`gruntas_harness::sync::placement::choose`); and golden CLI output
//! (`tests/golden/cases`), named here and added there by the ticket. The
//! contract is `gruntas_client::people_list`, `gruntas_client::cluster` and
//! `presence::Teammates`, whose shared vectors are
//! `crates/gruntas-core/tests/fixtures/people_list_vectors.json`.

/// CL02 — Join a workspace once by a code from an admin. Two people on
/// one stand-in — Maya, the workspace's owner, and Dana with two machines
/// — and Eve, a member who has not joined, each device with its own home,
/// driven through `gruntas_harness::sync::people`.
mod cl02 {
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::device_chain::{Chain, Change as DeviceChange, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::pairing::PairingCode;
    use gruntas_client::people_list::{Change, Person, Signer, STALE_AFTER};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::people::{self, Me, State, Timing};
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const T: u64 = 1_790_000_000;
    const DAY: u64 = 24 * 60 * 60;

    fn fast() -> Timing {
        Timing { poll: Duration::from_millis(20), wait: Duration::from_secs(20) }
    }

    /// One machine of a person: its keys, its client and its home.
    struct Device {
        api: Client,
        device: DeviceKey,
        signing: SigningKey,
        home: PathBuf,
    }

    /// A person: their device list, user keys and machines.
    struct Who {
        chain: Chain,
        keys: UserKeys,
        user: String,
        name: &'static str,
        email: String,
        devices: Vec<Device>,
    }

    impl Who {
        fn me(&self, i: usize) -> Me<'_> {
            let d = &self.devices[i];
            Me { api: &d.api, chain: &self.chain, epoch: 1, device: d.device.id(), signing: &d.signing, keys: &self.keys, user: self.user.clone(), name: self.name.into(), home: &d.home }
        }
    }

    struct World {
        _registry: gruntas_devregistry::Running,
        url: String,
        shift: Arc<AtomicI64>,
        ws: String,
        maya: Who,
        dana: Who,
        eve: Who,
        root: PathBuf,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn subject(name: &str, d: &DeviceKey, s: &SigningKey) -> Subject {
        Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: d.public(), signing: s.public() }
    }

    fn signed(url: &str, token: &str, d: &DeviceKey, s: &SigningKey) -> Client {
        let own = SigningKey::from_secret(&*s.secret_bytes()).unwrap();
        Client::new(url, token).signed_by(DeviceSigner::new(d.id(), own).shared())
    }

    /// A person with machines `names` on the stand-in at `url`.
    fn person(url: &str, root: &std::path::Path, name: &'static str, names: &[&str]) -> Who {
        let keys: Vec<(DeviceKey, SigningKey)> = names.iter().map(|_| (DeviceKey::generate(), SigningKey::generate())).collect();
        let token = |m: &str| format!("krowk_sk_cl02{name}#{m}");
        let (chain, start) = Chain::start(subject(names[0], &keys[0].0, &keys[0].1), &keys[0].1, None, T).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let first = signed(url, &token(names[0]), &keys[0].0, &keys[0].1);
        let init = ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(keys[0].0.id().to_string(), hex(&start.newest.wrap_to(&keys[0].0.public()).unwrap()))], start_over: false };
        first.init_device_list(&init).unwrap();
        let (mut chain, mut newest) = (chain, start.newest.clone());
        for (i, n) in names.iter().enumerate().skip(1) {
            let (next, added) = chain.batch(&newest, vec![DeviceChange::Add(subject(n, &keys[i].0, &keys[i].1))], keys[0].0.id(), &keys[0].1, T + i as u64).unwrap();
            let post = ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(keys[i].0.id().to_string(), hex(&added.newest.wrap_to(&keys[i].0.public()).unwrap()))], start_over: false };
            first.append_device_list(&post).unwrap();
            signed(url, &token(n), &keys[i].0, &keys[i].1).claim_key_device().unwrap();
            (chain, newest) = (next, added.newest);
        }
        let key = first.verify_key().unwrap();
        let devices = names
            .iter()
            .zip(keys)
            .map(|(n, (d, s))| {
                let home = root.join(format!("{name}-{n}"));
                std::fs::create_dir_all(&home).unwrap();
                Device { api: signed(url, &token(n), &d, &s), device: d, signing: s, home }
            })
            .collect();
        Who { chain, keys: UserKeys::new(newest, []).unwrap(), user: key.user_id, name, email: key.email, devices }
    }

    fn world(test: &str) -> World {
        let shift = Arc::new(AtomicI64::new(0));
        let config = gruntas_devregistry::Config { clock: Some(gruntas_devregistry::shifted_clock(shift.clone())), ..Default::default() };
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), config).unwrap();
        let url = format!("{}/v1", registry.url());
        let root = std::env::temp_dir().join(format!("gruntas-cl02-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let maya = person(&url, &root, "maya", &["desk"]);
        let dana = person(&url, &root, "dana", &["laptop", "rig"]);
        let eve = person(&url, &root, "eve", &["box"]);
        // Maya's key derives the workspace, so she owns it; Dana and Eve
        // are members by her invitation, the registry's word alone.
        let ws = maya.devices[0].api.verify_key().unwrap().workspace;
        for who in [&dana, &eve] {
            maya.devices[0].api.invite_member(&ws, &who.email).unwrap();
        }
        World { _registry: registry, url, shift, ws, maya, dana, eve, root }
    }

    impl World {
        /// Maya's desk opens the workspace: entry 0.
        fn started(&self) {
            assert!(matches!(people::open(&self.maya.me(0), &self.ws, "owner", T).unwrap(), State::Pinned(_)));
        }

        fn member(&self, who: &Who) -> gruntas_api::clusters::Member {
            self.maya.devices[0].api.members(&self.ws).unwrap().into_iter().find(|m| m.user_id == who.user).unwrap()
        }

        /// Maya invites `who`, whose device `i` types `typed(code)`: both
        /// sides' results.
        fn invite_join(&self, who: &Who, i: usize, typed: impl FnOnce(&str) -> String + Send) -> (Result<gruntas_client::people_list::PeopleList, people::Refused>, Result<people::Joined, people::Refused>) {
            let member = self.member(who);
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            std::thread::scope(|s| {
                let admin = s.spawn(|| people::invite(&self.maya.me(0), &self.ws, &member, |c| tx.send(c.to_string()).unwrap(), &fast(), T + 10));
                let shown = rx.recv().unwrap();
                let code = PairingCode::parse(&typed(&shown)).unwrap();
                let joined = people::join(&who.me(i), code, None, &fast());
                (admin.join().unwrap(), joined)
            })
        }

        fn head(&self, who: &Who, i: usize) -> State {
            people::read(&who.me(i), &self.ws).unwrap()
        }
    }

    fn pinned(s: &State) -> &gruntas_client::people_list::PeopleList {
        match s {
            State::Pinned(l) => l,
            other => panic!("not pinned: {other:?}"),
        }
    }

    /// The stand-in, playing a hostile registry, puts `e` at the end of
    /// the workspace's list unverified.
    fn inject(url: &str, ws: &str, e: &gruntas_client::people_list::SignedEntry) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let body = format!(r#"{{"bytes":"{}","signature":"{}"}}"#, hex(&e.bytes), hex(&e.signature));
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/inject?ws={ws} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    #[test]
    fn cl02_two_people_on_the_stand_in_invite_then_join_and_both_pin_the_same_head() {
        let w = world("join");
        w.started();
        let (admin, joined) = w.invite_join(&w.dana, 0, |c| c.to_lowercase().replace('-', " "));
        let (admin, joined) = (admin.unwrap(), joined.unwrap());
        assert_eq!(joined.workspace, w.ws);
        assert_eq!(admin.head(), joined.list.head(), "the admin's add entry is the head the joiner pinned");
        assert_eq!(people::local_pin(&w.maya.devices[0].home, &w.ws), Some(admin.head()));
        assert_eq!(people::local_pin(&w.dana.devices[0].home, &w.ws), Some(admin.head()));
        let l = pinned(&w.head(&w.dana, 0)).clone();
        let dana = l.person(&w.dana.chain.root()).unwrap();
        assert_eq!((dana.user.as_str(), l.is_admin(&dana.root)), (w.dana.user.as_str(), false), "a member, not an admin");
        assert!(l.is_admin(&w.maya.chain.root()));
        // The copy both read.
        let code = PairingCode::parse("K7Q2M9XD").unwrap();
        assert_eq!(people::invite_line("Dana", &code, "Acme"), "Tell Dana this code: K7Q2-M9XD (10 minutes). Admins of Acme decide who's on this list.");
        assert_eq!(people::joined_lines("Acme", Some(4))[0], "You're in Acme. Your agents can now use 4 teammates' machines when yours are busy.");
    }

    #[test]
    fn cl02_the_invitees_second_device_pins_the_same_head_with_no_code() {
        let w = world("second");
        w.started();
        let (admin, joined) = w.invite_join(&w.dana, 0, str::to_owned);
        joined.unwrap();
        assert_eq!(people::local_pin(&w.dana.devices[1].home, &w.ws), None, "the rig never saw the code");
        let l = pinned(&w.head(&w.dana, 1)).clone();
        assert_eq!(l.head(), admin.unwrap().head(), "the rig pins the head the laptop recorded in Dana's sealed state");
        assert_eq!(people::local_pin(&w.dana.devices[1].home, &w.ws), Some(l.head()));
    }

    /// The stand-in serves an entry `forge` makes onto the list with Dana
    /// on it: every reader refuses the list, and nobody unpinned is handed
    /// one.
    fn injected_is_refused(test: &str, forge: impl Fn(&World, &gruntas_client::people_list::PeopleList) -> gruntas_client::people_list::SignedEntry) {
        let w = world(test);
        w.started();
        w.invite_join(&w.dana, 0, str::to_owned).1.unwrap();
        let l = pinned(&w.head(&w.maya, 0)).clone();
        let e = forge(&w, &l);
        // The registry's own write path refuses it, as the clients would.
        let refused = w.eve.devices[0].api.append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])]).unwrap_err();
        assert_eq!(refused.code(), "people_list_refused");
        inject(&w.url, &w.ws, &e);
        for (who, d) in [(&w.maya, 0), (&w.dana, 0), (&w.dana, 1)] {
            let refused = people::read(&who.me(d), &w.ws).unwrap_err();
            assert_eq!(refused.code, "people_list_refused", "{} {d}: {refused}", who.name);
            assert!(refused.message.contains("not an admin") || refused.message.contains("owner"), "{refused}");
        }
        assert_eq!(people::read(&w.eve.me(0), &w.ws).unwrap(), State::NotJoined);
    }

    fn by(who: &Who) -> Signer {
        Signer { root: who.chain.root(), device_seq: who.chain.head().seq, device: who.devices[0].device.id() }
    }

    #[test]
    fn cl02_a_registry_injected_person_or_admin_entry_is_refused_by_every_reader() {
        // Eve's device signs her own add.
        injected_is_refused("inject-person", |w, l| {
            let eve = Person { root: w.eve.chain.root(), epoch: 1, device_seq: w.eve.chain.head().seq, user: w.eve.user.clone(), name: "Eve".into() };
            l.next_entry(Change::Add(eve), by(&w.eve), T + 20).sign(&w.eve.devices[0].signing).unwrap()
        });
        // Dana's laptop makes Dana an admin.
        injected_is_refused("inject-admin", |w, l| {
            l.next_entry(Change::AdminOn(w.dana.chain.root()), by(&w.dana), T + 20).sign(&w.dana.devices[0].signing).unwrap()
        });
    }

    /// The stand-in serves an empty list to people who pinned one: a
    /// rollback, refused, and no owner's device starts a fork of it.
    #[test]
    fn cl02_an_empty_list_served_after_a_pin_is_a_rollback_and_starts_nothing() {
        let w = world("emptied");
        w.started();
        let addr = w.url.trim_start_matches("http://").trim_end_matches("/v1");
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/inject?ws={}&clear=1 HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", w.ws).unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert_eq!(people::open(&w.maya.me(0), &w.ws, "owner", T + 5).unwrap_err().code, "people_list_refused");
        assert!(w.maya.devices[0].api.people_list(&w.ws).unwrap().entries.is_empty(), "no second entry 0 was signed");
    }

    #[test]
    fn cl02_entry_0_lists_only_its_signer_and_other_existing_members_read_not_joined_yet() {
        let w = world("entry0");
        // A member's device opening a workspace with no list starts nothing.
        assert_eq!(people::open(&w.dana.me(0), &w.ws, "member", T).unwrap(), State::NoList);
        w.started();
        let l = pinned(&w.head(&w.maya, 0)).clone();
        assert_eq!(l.head().seq, 0);
        assert_eq!(l.people().len(), 1, "entry 0 names only its signer");
        assert_eq!((l.people()[0].root, l.owner(), l.is_admin(&w.maya.chain.root())), (w.maya.chain.root(), &w.maya.chain.root(), true));
        // Opening again starts nothing more.
        assert_eq!(pinned(&people::open(&w.maya.me(0), &w.ws, "owner", T + 1).unwrap()).head(), l.head());
        // Dana and Eve, members by the registry's word, read as not joined.
        assert_eq!(people::read(&w.dana.me(0), &w.ws).unwrap(), State::NotJoined);
        let rows = people::rows(Some(&l), &w.maya.devices[0].api.members(&w.ws).unwrap());
        let not_joined: Vec<_> = rows.iter().filter(|r| !r.joined).map(|r| r.user.clone()).collect();
        assert_eq!(not_joined, vec![w.dana.user.clone(), w.eve.user.clone()]);
        assert!(rows.iter().any(|r| r.user == w.maya.user && r.joined && r.owner && r.admin));
        // Their own machines' work is untouched: only teammates' is refused.
        assert!(people::admit_teammates(&State::NotJoined, T, "laptop", "Acme").is_err());
    }

    #[test]
    fn cl02_a_wrong_or_expired_code_or_a_second_attempt_leaves_the_pairing_dead() {
        let w = world("dead");
        w.started();
        // Wrong: one guess, then both sides fail and the invite is gone.
        let (admin, joined) = w.invite_join(&w.dana, 0, |c| if c.starts_with('2') { "3333-3333".into() } else { "2222-2222".into() });
        assert_eq!(admin.unwrap_err().code, "pairing_failed");
        assert_eq!(joined.unwrap_err().code, "pairing_failed");
        // A second attempt with the right code finds nothing to join.
        assert_eq!(people::join(&w.dana.me(1), PairingCode::parse("2222-2222").unwrap(), None, &fast()).unwrap_err().code, "no_invite");
        assert_eq!(people::read(&w.dana.me(0), &w.ws).unwrap(), State::NotJoined);
        // Expired: ten minutes pass before Dana types it.
        let member = w.member(&w.dana);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let slow = Timing { poll: Duration::from_millis(20), wait: Duration::from_secs(3) };
        std::thread::scope(|s| {
            let admin = s.spawn(|| people::invite(&w.maya.me(0), &w.ws, &member, |c| tx.send(c.to_string()).unwrap(), &slow, T + 30));
            let shown = rx.recv().unwrap();
            w.shift.store(11 * 60 * 1000, Ordering::SeqCst);
            let late = people::join(&w.dana.me(0), PairingCode::parse(&shown).unwrap(), None, &fast());
            assert_eq!(late.unwrap_err().code, "no_invite");
            assert_eq!(admin.join().unwrap().unwrap_err().code, "pairing_failed");
        });
        assert_eq!(pinned(&w.head(&w.maya, 0)).people().len(), 1, "nobody was added");
    }

    #[test]
    fn cl02_a_list_head_7_days_stale_on_a_test_clock_refuses_teammates_work_with_the_staleness_line_and_a_re_sign_restores_it()
     {
        let w = world("stale");
        w.started();
        w.invite_join(&w.dana, 0, str::to_owned).1.unwrap();
        let fresh = w.head(&w.dana, 0);
        assert_eq!(people::admit_teammates(&fresh, T + DAY, "laptop", "Acme"), Ok(()));
        let late = T + 10 + STALE_AFTER + 1;
        assert_eq!(
            people::admit_teammates(&fresh, late, "laptop", "Acme"),
            Err("laptop hasn't heard from Acme's people list in 7 days. It's taking only your work until it does.".into())
        );
        // Not due yet three days in; due after; the re-sign restores it.
        assert!(!people::refresh_if_due(&w.maya.me(0), &w.ws, T + 2 * DAY).unwrap());
        assert!(!people::refresh_if_due(&w.dana.me(0), &w.ws, late).unwrap(), "only an admin re-signs");
        assert!(people::refresh_if_due(&w.maya.me(0), &w.ws, late).unwrap());
        let resigned = w.head(&w.dana, 0);
        assert_eq!(pinned(&resigned).head().seq, pinned(&fresh).head().seq + 1);
        assert_eq!(people::admit_teammates(&resigned, late, "laptop", "Acme"), Ok(()));
    }

    #[test]
    fn cl02_gruntas_invite_is_refused_unattended_and_for_a_non_admin() {
        let w = world("mcp");
        w.started();
        w.invite_join(&w.dana, 0, str::to_owned).1.unwrap();
        let state = |who: &Who| w.head(who, 0);
        let refused = people::may_invite(false, &state(&w.maya), &w.maya.chain.root()).unwrap_err();
        assert_eq!(refused.code, "unattended");
        let refused = people::may_invite(true, &state(&w.dana), &w.dana.chain.root()).unwrap_err();
        assert_eq!(refused.code, "not_an_admin");
        assert_eq!(people::may_invite(true, &State::NotJoined, &w.eve.chain.root()).unwrap_err().code, "not_joined");
        assert_eq!(people::may_invite(true, &state(&w.maya), &w.maya.chain.root()), Ok(()));
        // And the invite itself refuses Dana, whatever asks.
        let eve = w.member(&w.eve);
        let r = people::invite(&w.dana.me(0), &w.ws, &eve, |_| panic!("no code for a non-admin"), &fast(), T + 40);
        assert_eq!(r.unwrap_err().code, "not_an_admin");
    }
}

/// CL03 — Share a machine with a cluster. One person with two machines
/// (desk and laptop) and a stranger, against one stand-in; the command
/// line's own paths are its golden cases (`cluster-*`,
/// `instance-share-*`, `connect-shareable-*` in `tests/golden/cases-full`).
#[cfg(unix)]
mod cl03 {
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::cluster::{Record, SignedRecord, State};
    use gruntas_client::device_chain::{Chain, Change as ListChange, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceId, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::people_list::{Change, PeopleList, Person, Signer};
    use gruntas_client::presence::{self, AnnouncedInstance, Announcement};
    use gruntas_harness::instances::{from_config_json, Registry};
    use gruntas_harness::sync::sharing::{self, view, Sharing};
    use std::collections::BTreeSet;
    use std::net::TcpListener;

    const T: u64 = 1_790_000_000;
    const WS: &str = "ws_acme";

    struct Machine {
        key: DeviceKey,
        signing: SigningKey,
    }

    impl Machine {
        fn new() -> Machine {
            Machine { key: DeviceKey::generate(), signing: SigningKey::generate() }
        }
        fn id(&self) -> DeviceId {
            self.key.id()
        }
        fn subject(&self, name: &str) -> Subject {
            Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: self.key.public(), signing: self.signing.public() }
        }
        fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing.secret_bytes()[..]).unwrap()
        }
    }

    /// A person with two machines, desk and laptop, on their device list on
    /// the stand-in; `token` names their plan (`business` in it is
    /// Business, else Pro).
    struct Owner {
        desk: Machine,
        laptop: Machine,
        chain: Chain,
        client: Client,
        name: &'static str,
    }

    fn owner(url: &str, token: &str, name: &'static str) -> Owner {
        let (desk, laptop) = (Machine::new(), Machine::new());
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing, None, T).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let client = Client::new(url, token).signed_by(DeviceSigner::new(desk.id(), desk.signing()).shared());
        client.init_device_list(&ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(desk.id().to_string(), hex(&start.newest.wrap_to(&desk.key.public()).unwrap()))], start_over: false }).unwrap();
        let (chain, added) = chain.batch(&start.newest, vec![ListChange::Add(laptop.subject("laptop"))], desk.id(), &desk.signing, T + 1).unwrap();
        client.append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(laptop.id().to_string(), hex(&added.newest.wrap_to(&laptop.key.public()).unwrap()))], start_over: false }).unwrap();
        Owner { desk, laptop, chain, client, name }
    }

    impl Owner {
        fn person(&self) -> Person {
            Person { root: self.chain.root(), epoch: 1, device_seq: self.chain.head().seq, user: format!("user_{}", self.name), name: self.name.into() }
        }
        /// A record about desk, signed by `by` of this person's machines.
        fn record(&self, revision: u64, joined: bool, instances: &[&str], by: &Machine) -> SignedRecord {
            let instances: BTreeSet<String> = instances.iter().map(|s| s.to_string()).collect();
            sharing::record(revision - 1, WS, "default", joined, 2, &instances, &self.chain, self.desk.id(), by.id(), &by.signing(), T + 10).unwrap()
        }
        fn put(&self, r: &SignedRecord) -> u64 {
            self.client.put_cluster_record(WS, &r.bytes, &r.signature).unwrap()
        }
        fn served(&self) -> Vec<SignedRecord> {
            self.client.cluster_records(WS).unwrap().into_iter().map(|s| SignedRecord::from_parts(s.bytes, &s.signature).unwrap()).collect()
        }
    }

    fn stand_in() -> (gruntas_devregistry::Running, String) {
        let r = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", r.url());
        (r, url)
    }

    /// work-api (an API key), bedrock (Claude Code on Bedrock), the
    /// implicit claude and codex (subscriptions), and claude:personal.
    fn registry() -> Registry {
        let cfg = from_config_json(&serde_json::json!({"instances": {
            "work-api": {"kind": "anthropic-api", "apiKeyEnv": "WORK_KEY"},
            "bedrock": {"kind": "claude-code", "env": {"CLAUDE_CODE_USE_BEDROCK": "1"}},
            "not-bedrock": {"kind": "claude-code", "env": {"CLAUDE_CODE_USE_BEDROCK": "false"}},
            "claude:keyed": {"kind": "claude-code", "apiKeyEnv": "TEAM_KEY"},
            "claude:personal": {"kind": "claude-code"},
            "supergrok": {"kind": "xai-oauth"},
        }}))
        .unwrap();
        Registry::resolve(&cfg, &|_| String::new())
    }

    fn ready(name: &str) -> AnnouncedInstance {
        AnnouncedInstance { name: name.into(), kind: "anthropic-api".into(), ready: true, state: "ready".into(), fix: None, models: vec!["claude-opus-5-5".into()], limit: None }
    }

    fn announcement(teammates: Option<presence::Teammates>) -> Announcement {
        Announcement { device: "d".into(), name: "desk".into(), os: "linux".into(), version: "dev".into(), online_since_ms: 0, instances: vec![ready("work-api")], directories: Vec::new(), sessions: Vec::new(), capacity: None, repositories: Vec::new(), accepting: true, steer: None, form: None, not_accepting_reason: None, assistant_record: 0, capabilities: Vec::new(), teammates }
    }

    #[test]
    fn cl03_joining_and_leaving_are_signed_by_an_owner_device() {
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mut held = Sharing::default();
        // Join on desk itself: revision 1, in, signed by desk.
        let joined = held.record(WS, "default", true, 2, &BTreeSet::from(["work-api".to_string()]), &maya.chain, maya.desk.id(), maya.desk.id(), &maya.desk.signing(), T + 10).unwrap();
        assert_eq!(maya.put(&joined), 1);
        let served = maya.served();
        let r = served[0].verify(&maya.chain).unwrap();
        assert_eq!((r.state, r.revision, r.signer, r.machine, r.slots, r.instances.clone()), (State::In, 1, maya.desk.id(), maya.desk.id(), 2, vec!["work-api".to_string()]));
        held.set(WS, "default", 1, true);
        // Leave: revision 2, left, still signed by an owner device.
        let left = held.record(WS, "default", false, 2, &BTreeSet::new(), &maya.chain, maya.desk.id(), maya.desk.id(), &maya.desk.signing(), T + 11).unwrap();
        assert_eq!(maya.put(&left), 2);
        let r = maya.served()[0].verify(&maya.chain).unwrap();
        assert_eq!((r.state, r.revision, r.slots, r.instances.len()), (State::Left, 2, 0, 0));
        // From laptop, another of maya's machines: just as much hers.
        let back = maya.record(3, true, &["work-api"], &maya.laptop);
        assert_eq!(maya.put(&back), 3);
        assert_eq!(maya.served()[0].verify(&maya.chain).unwrap().signer, maya.laptop.id());
        // A device not on her list signs nothing she reads.
        let stranger = Machine::new();
        let forged = maya.record(4, false, &[], &stranger);
        assert_eq!(forged.verify(&maya.chain).unwrap_err().code, "unknown_signer");
    }

    #[test]
    fn cl03_a_registry_only_add_or_remove_has_no_effect_on_the_machine() {
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mallory = owner(&url, "krowk_sk_cl03_mallory#desk", "mallory");
        let reg = registry();
        let mut desk = Sharing::default();
        assert!(desk.take_up(&maya.record(1, true, &["work-api"], &maya.desk), &maya.chain, maya.desk.id(), &reg).unwrap());
        let before = desk.clone();
        let offer = |s: &Sharing| s.teammates(&maya.chain.root(), &["work-api".into()], 4, 0);
        assert!(offer(&before).is_some());

        // The registry withholds every record: desk holds its own.
        assert!(maya.client.cluster_records(WS).unwrap().is_empty());
        assert_eq!(offer(&desk), offer(&before));
        // A removal the registry makes up: signed by no device of maya's,
        // or by another person's device about maya's desk.
        let made_up = Record { workspace: WS.into(), cluster: "default".into(), machine: maya.desk.id(), revision: 2, state: State::Left, slots: 0, instances: Vec::new(), time: T + 20, owner: maya.chain.root(), signer: maya.desk.id() };
        let unsigned = SignedRecord { bytes: made_up.encode().unwrap(), signature: [7; 64] };
        assert_eq!(desk.take_up(&unsigned, &maya.chain, maya.desk.id(), &reg).unwrap_err(), "the cluster record is refused: its signature does not verify");
        let theirs = Record { owner: mallory.chain.root(), signer: mallory.desk.id(), ..made_up.clone() }.sign(&mallory.desk.signing).unwrap();
        assert!(desk.take_up(&theirs, &maya.chain, maya.desk.id(), &reg).is_err());
        assert_eq!(desk, before, "neither took desk out");
        // An add the registry makes up, for a machine in no cluster.
        let mut laptop = Sharing::default();
        let added = Record { machine: maya.laptop.id(), state: State::In, slots: 2, instances: vec!["work-api".into()], revision: 1, ..made_up.clone() };
        let added = SignedRecord { bytes: added.encode().unwrap(), signature: [7; 64] };
        assert!(laptop.take_up(&added, &maya.chain, maya.laptop.id(), &reg).is_err());
        assert!(laptop.private(), "nor put laptop in");
        // An old record replayed: older than desk holds, so nothing.
        let mut gone = desk.clone();
        gone.take_up(&maya.record(2, false, &[], &maya.laptop), &maya.chain, maya.desk.id(), &reg).unwrap();
        assert!(gone.private());
        assert!(!gone.take_up(&maya.record(1, true, &["work-api"], &maya.desk), &maya.chain, maya.desk.id(), &reg).unwrap());
        assert!(gone.private(), "a replayed join puts it back in no cluster");
    }

    #[test]
    fn cl03_marking_a_subscription_login_shareable_is_refused_by_cluster_join_connect_and_instance_share() {
        let reg = registry();
        for ok in ["work-api", "bedrock", "claude:keyed"] {
            assert_eq!(sharing::shareable(reg.get(ok).unwrap()), Ok(()), "{ok}");
        }
        for never in ["claude", "codex", "claude:personal", "supergrok", "not-bedrock"] {
            let why = sharing::shareable(reg.get(never).unwrap()).unwrap_err();
            assert!(why.starts_with(&format!("{never} is a subscription")) && why.contains("is never shared") && why.contains("terms forbid"), "{why}");
            // `instance share` and `connect --shareable` mark through this.
            let mut s = Sharing::default();
            assert_eq!(s.mark(reg.get(never).unwrap(), true), Err(why.clone()));
            assert!(s.shareable.is_empty());
        }
        // `cluster join` from another of the owner's machines: a record
        // naming a subscription is not taken up on the machine.
        let (_r, url) = stand_in();
        let maya = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let mut desk = Sharing::default();
        let err = desk.take_up(&maya.record(1, true, &["claude:personal"], &maya.laptop), &maya.chain, maya.desk.id(), &reg).unwrap_err();
        assert!(err.contains("is never shared"), "{err}");
        assert!(desk.private() && desk.shareable.is_empty());
    }

    #[test]
    fn cl03_the_announcement_shows_owner_clusters_shareable_instances_and_teammate_slots() {
        let home = std::env::temp_dir().join(format!("gruntas-cl03-announce-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut s = Sharing::default();
        s.shareable.insert("work-api".into());
        s.set(WS, "default", 1, true);
        s.save(&home).unwrap();
        let mut a = announcement(None);
        a.capacity = Some(presence::Capacity { cores: 8, load_1m: 0.0, free_memory: 0, build_slots: presence::Slots::default(), agent_slots: presence::Slots { in_use: 1, total: 4 } });
        let owner = [9; 32];
        a.teammates = gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &["work-api".to_string()]);
        let t = a.teammates.clone().unwrap();
        assert_eq!(t.owner, hex(&owner));
        assert_eq!(t.clusters, vec![presence::ClusterRef { workspace: WS.into(), cluster: "default".into() }]);
        assert_eq!(t.shareable, vec!["work-api".to_string()]);
        assert_eq!(t.slots, presence::Slots { in_use: 0, total: 2 }, "half of 4, rounded up");
        let json = serde_json::to_value(&a).unwrap();
        assert_eq!(json["teammates"]["slots"], serde_json::json!({"inUse": 0, "total": 2}));
        let back: Announcement = serde_json::from_value(json).unwrap();
        assert!(back.usable_by_teammates());
        assert_eq!(back.shareable_models().collect::<Vec<_>>(), ["claude-opus-5-5"]);
        // A mark on an instance that is no longer shareable offers nothing.
        assert_eq!(gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &[]), None);
        // Private again: nothing offered.
        s.set(WS, "default", 2, false);
        s.save(&home).unwrap();
        assert_eq!(gruntas_harness::sync::announce::teammates_offer(&home, &owner, &a, &["work-api".to_string()]), None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn cl03_an_older_daemons_announcement_is_never_usable_by_teammates() {
        let mut json = serde_json::to_value(announcement(None)).unwrap();
        json.as_object_mut().unwrap().remove("teammates");
        let older: Announcement = serde_json::from_value(json.clone()).unwrap();
        assert!(older.teammates.is_none() && !older.usable_by_teammates());
        // One that names teammates in a shape it can't read reads as none.
        json["teammates"] = serde_json::json!({"owner": 7});
        assert!(!serde_json::from_value::<Announcement>(json).unwrap().usable_by_teammates());
        // In a cluster, but its shareable instance isn't one it has ready.
        let t = presence::Teammates { owner: "aa".into(), clusters: vec![presence::ClusterRef { workspace: WS.into(), cluster: "default".into() }], shareable: vec!["gone".into()], slots: presence::Slots { in_use: 0, total: 2 }, spend: Vec::new() };
        assert!(!announcement(Some(t)).usable_by_teammates());
    }

    #[test]
    fn cl03_named_cluster_commands_are_refused_on_free_and_pro_and_a_frozen_cluster_says_why() {
        let (_r, url) = stand_in();
        let pro = owner(&url, "krowk_sk_cl03_maya#desk", "maya");
        let (list, e0) = PeopleList::start(WS, pro.person(), &pro.chain, pro.desk.id(), &pro.desk.signing, T).unwrap();
        pro.client.append_people(WS, &[(&e0.bytes, &e0.signature)]).unwrap();
        let signer = Signer { root: pro.chain.root(), device_seq: pro.chain.head().seq, device: pro.desk.id() };
        let create = list.next_entry(Change::CreateCluster("design".into()), signer, T + 1).sign(&pro.desk.signing).unwrap();
        let refused = pro.client.append_people(WS, &[(&create.bytes, &create.signature)]).unwrap_err();
        assert_eq!((refused.status, refused.code()), (402, "named_clusters_need_business".to_string()));
        assert_eq!(view::NAMED_ON_BUSINESS, "Named clusters are on Business — default works now: --on cluster:default");

        // On Business it is made, and listed unfrozen.
        let (_r2, url2) = stand_in();
        let biz = owner(&url2, "krowk_sk_business_cl03_ana#desk", "ana");
        let (list, e0) = PeopleList::start(WS, biz.person(), &biz.chain, biz.desk.id(), &biz.desk.signing, T).unwrap();
        let signer = Signer { root: biz.chain.root(), device_seq: biz.chain.head().seq, device: biz.desk.id() };
        let create = list.next_entry(Change::CreateCluster("design".into()), signer, T + 1).sign(&biz.desk.signing).unwrap();
        biz.client.append_people(WS, &[(&e0.bytes, &e0.signature), (&create.bytes, &create.signature)]).unwrap();
        let named = biz.client.named_clusters(WS).unwrap();
        assert_eq!((named[0].name.as_str(), named[0].frozen), ("design", false));
        // After a downgrade (the stand-in's plan is the key's): still
        // listed, frozen, and it says why.
        let downgraded = owner(&url2, "krowk_sk_cl03_ana_pro#desk", "ana");
        let named = downgraded.client.named_clusters(WS).unwrap();
        assert_eq!((named[0].name.as_str(), named[0].frozen), ("design", true));
        assert_eq!(view::frozen("design", "Acme", "pro"), "design is frozen: named clusters are on Business, and Acme is on Pro now — it takes no new tasks until an owner upgrades: gruntas billing");
        let c = view::Cluster { name: "design".into(), frozen: true, machines: Vec::new() };
        assert!(view::show("Acme", "pro", &c).contains("design is frozen: named clusters are on Business"));
    }

    #[test]
    fn cl03_golden_output_for_cluster_cluster_show_the_join_prompt_and_the_nudge() {
        let m = |name: &str, owner: &str, state: view::State| view::Machine { name: name.into(), owner: owner.into(), state };
        let room = view::State::Online { in_use: 0, total: 2 };
        let full = view::State::Online { in_use: 2, total: 2 };
        let default = view::Cluster { name: "default".into(), frozen: false, machines: vec![m("desk", "you", room), m("rig", "Maya", room), m("mini", "Maya", room), m("box", "Dana", full), m("old", "Dana", view::State::Offline)] };
        let design = view::Cluster { name: "design".into(), frozen: false, machines: vec![m("rig", "Maya", full), m("box", "Dana", full)] };
        assert_eq!(
            view::list("Acme", "business", &[default.clone(), design], &["laptop".into()]),
            "default  Acme's default cluster   5 machines · 3 have room\n\
             design                            2 machines · full\n\
             laptop  Private — only you\n"
        );
        assert_eq!(
            view::show("Acme", "business", &default),
            "Acme's default cluster — 5 machines\n\
             \x20 desk  you   online · 2 of 2 teammate slots free\n\
             \x20 rig   Maya  online · 2 of 2 teammate slots free\n\
             \x20 mini  Maya  online · 2 of 2 teammate slots free\n\
             \x20 box   Dana  online · full (2 of 2 teammate slots in use)\n\
             \x20 old   Dana  offline\n"
        );
        let account = |name: &str, what: &str| view::Account { name: name.into(), what: what.into() };
        assert_eq!(
            view::join_prompt("desk", &view::label("Acme", "default"), &[account("work-api", "API key")], &[account("claude:personal", "subscription")], 2, 4),
            "Share desk with Acme's default cluster? Teammates can run tasks here; you can't see their sessions.\n\
             \x20 Account for their tasks:  work-api (API key)   [claude:personal is a subscription and is never shared]\n\
             \x20 Teammate slots:           2 of 4\n"
        );
        assert_eq!(view::joined("desk", "default"), "desk is shared. Undo: gruntas cluster leave default");
        assert_eq!(view::nudge("desk", "Acme"), "desk is private. Share it with Acme: gruntas cluster join default");
        assert_eq!(view::install_question("Acme"), "Share this machine with Acme? Teammates can start agents on it. [y/N]");
        assert_eq!(view::not_yours("design"), "design isn't a cluster you're in — yours: gruntas cluster");
    }
}

/// CL04 — Admit and revoke teammates on a shared machine.
mod cl04 {
    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_a_teammates_delegated_task_runs_on_the_owners_shareable_instance_readable_by_the_teammate_not_the_owner()
     {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_each_failed_admission_condition_refuses_before_start_with_its_reason() {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_the_stand_in_asserting_a_non_member_or_a_device_not_on_their_list_is_refused() {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_the_teammate_steers_and_interrupts_their_own_session_and_nobody_elses_at_every_steer_setting()
     {
        unimplemented!("CL04");
    }

    #[test]
    #[ignore = "pending CL04: admit and revoke teammates on a shared machine"]
    fn cl04_on_removal_no_new_turn_starts_and_a_running_turn_stops_at_the_10_minute_window_on_a_test_clock_and_the_log_says_so()
     {
        unimplemented!("CL04");
    }
}

/// CL05 — Place work on teammates' machines with `--on cluster:`. The
/// placement tests run `placement::choose` on candidates alone.
mod cl05 {
    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_takes_own_machines_first_and_teammates_only_when_own_are_busy() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_never_crosses_the_workspace_boundary_unpinned() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_narrows_teammates_to_the_configured_cluster_and_on_beats_it() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_skips_a_teammate_machine_with_each_reason() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_placement_choose_skips_an_over_limit_machine_and_strict_refuses() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_golden_output_for_the_placement_line_the_30_day_notice_and_every_refusal() {
        unimplemented!("CL05");
    }

    #[test]
    #[ignore = "pending CL05: place work on teammates' machines with --on cluster:"]
    fn cl05_gruntas_delegate_with_host_cluster_default_places_on_a_teammates_machine_on_the_stand_in()
     {
        unimplemented!("CL05");
    }
}

/// CL06 — Show owners what teammates spent on their shared keys.
///
/// The shared machine's ledger (`gruntas_harness::spend`), fed what the
/// budget metered of each teammate turn (`budget::Spend`), read as the
/// owner and as a teammate. The owner's `gruntas budget` is golden-tested
/// in `tests/golden/cases-full/budget-teammate-spend`.
mod cl06 {
    use gruntas_harness::budget::Spend;
    use gruntas_harness::host::Pricer;
    use gruntas_harness::protocol::Usage;
    use gruntas_harness::spend::{self, Reader, Turn};
    use std::path::PathBuf;
    use std::sync::Arc;

    const DANA: &str = "da";
    const LEE: &str = "1e";

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-cl06-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// $3 per million input tokens and $15 per million output, as one
    /// model is priced.
    fn pricer() -> Pricer {
        Arc::new(|_: &str, _: &str, u: &Usage| Some((u.input_tokens as f64 * 3.0 + u.output_tokens as f64 * 15.0) / 1e6))
    }

    /// One metered call of `input` and `output` tokens.
    fn turn(input: i64, output: i64) -> Spend {
        let mut s = Spend::default();
        s.add(&pricer(), "anthropic", "claude-sonnet-5-5", "claude-sonnet-5-5", &Usage { input_tokens: input, output_tokens: output, ..Usage::default() });
        s
    }

    /// Dana's session and Lee's, both on the owner's `work-api` key.
    fn two_teammates(home: &std::path::Path) {
        spend::record(home, &Turn::of(DANA, "Dana", "work-api", "s-dana", &turn(100_000, 10_000))).unwrap();
        spend::record(home, &Turn::of(DANA, "Dana", "work-api", "s-dana", &turn(20_000, 2_000))).unwrap();
        spend::record(home, &Turn::of(LEE, "Lee", "work-api", "s-lee", &turn(1_000_000, 0))).unwrap();
    }

    #[test]
    fn cl06_two_teammates_sessions_on_one_shared_key_show_as_two_rows_of_tokens_and_cost_in_gruntas_budget()
     {
        let home = home("rows");
        two_teammates(&home);
        let turns = spend::read(&home).unwrap();
        let rows = spend::totals(spend::seen_by(&turns, Reader::Owner));
        let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.instance.as_str(), r.sessions, r.tokens)).collect();
        assert_eq!(got, [("Dana", "work-api", 1, 132_000), ("Lee", "work-api", 1, 1_000_000)]);
        // Dana: 120k in at $3/M and 12k out at $15/M; Lee: 1M in.
        assert!((rows[0].usd - 0.54).abs() < 1e-9, "{}", rows[0].usd);
        assert!((rows[1].usd - 3.0).abs() < 1e-9, "{}", rows[1].usd);
        assert!(rows.iter().all(|r| !r.unpriced));
    }

    #[test]
    fn cl06_a_teammate_sees_only_their_own_totals_and_no_session_content_appears() {
        let home = home("own");
        two_teammates(&home);
        let turns = spend::read(&home).unwrap();
        let rows = spend::totals(spend::seen_by(&turns, Reader::Teammate(LEE)));
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].teammate.as_str(), rows[0].name.as_str()), (LEE, "Lee"));
        // Nothing a session said: the ledger's lines hold counts, a price
        // and the names they are grouped by, and no other field.
        let ledger = std::fs::read_to_string(spend::ledger(&home)).unwrap();
        for line in ledger.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(keys, ["cacheRead", "cacheWrite", "input", "instance", "name", "output", "reasoning", "session", "teammate", "timeMs", "usd"]);
        }
        // And what the announcement publishes is the totals, no more.
        let published = serde_json::to_value(&rows[0]).unwrap();
        let mut keys: Vec<&str> = published.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["generated", "instance", "name", "sessions", "teammate", "tokens", "usd"]);
    }

    /// The golden runner (`make golden`) holds `gruntas budget` to the case;
    /// this pins that the case is there and shows the owner both teammates.
    #[test]
    fn cl06_golden_output_for_the_owners_view() {
        let case = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/cases-full/budget-teammate-spend/expected");
        let expected = std::fs::read_to_string(&case).unwrap();
        assert!(expected.contains("What teammates spent on this machine's shared keys:"));
        assert!(expected.contains("  Dana  work-api  2 sessions  57,400 tokens  $0.37"));
        assert!(expected.contains("  Lee   work-api  1 session    1,000 tokens  $0.01"));
    }
}

/// CL07 — Prove clusters end to end against a hostile registry; the
/// stand-in misbehaves as CS10's does (`state::hostile`).
mod cl07 {
    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_adding_a_person_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_rolling_back_or_forking_the_people_list_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_withholding_a_removal_is_bounded_by_the_7_day_staleness() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_the_stand_in_adding_a_machine_to_a_cluster_is_refused() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_two_people_with_two_homes_each_invite_join_share_and_delegate_pinned_and_unpinned() {
        unimplemented!("CL07");
    }

    #[test]
    #[ignore = "pending CL07: prove clusters end to end against a hostile registry"]
    fn cl07_every_decline_path_subscription_only_slot_cap_over_limit_stale_list_passes_end_to_end()
    {
        unimplemented!("CL07");
    }
}
