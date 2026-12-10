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
        let t = presence::Teammates { owner: "aa".into(), clusters: vec![presence::ClusterRef { workspace: WS.into(), cluster: "default".into() }], shareable: vec!["gone".into()], slots: presence::Slots { in_use: 0, total: 2 }, spend: Vec::new(), people_list_at: 0 };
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

/// CL04 — Admit and revoke teammates on a shared machine. Maya owns the
/// workspace and shares her desk; Dana joins by code; Eve is a member by
/// the registry's word who never joined. Each device has its own home on
/// one stand-in, and every request goes over the teammate link through
/// it (`gruntas_client::teammate`, `gruntas_harness::sync::teammates`):
/// sealed on Dana's laptop, delivered in the desk's presence refresh,
/// answered there, opened on the laptop.
mod cl04 {
    use gruntas_api::Client;
    use gruntas_api::sync::{DeliveredCommand, ListPost};
    use gruntas_client::device_chain::{Chain, Kind, Subject};
    use gruntas_client::e2e::{self, hex, ChunkReader, ChunkSealer, DeviceKey, DeviceSigner, Label, SessionKey, SessionKeys, SigningKey};
    use gruntas_client::host_command::{HostAnswer, JobRef};
    use gruntas_client::pairing::PairingCode;
    use gruntas_client::people_list::{Change, PeopleList, Signer};
    use gruntas_client::presence::AnnouncedInstance;
    use gruntas_client::session_record;
    use gruntas_client::teammate::{self, Asker, Refusal, Request, Revocations, SessionGrant, TeammateRun, Turn};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::people::{self, Me, State, Timing};
    use gruntas_harness::sync::sharing::Sharing;
    use gruntas_harness::sync::teammates::{self, Host, Hosted, Now};
    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::time::Duration;

    const T: u64 = 1_790_000_000;
    const MODEL: &str = "claude-opus-5-5";
    /// When Dana stops waiting: a few minutes past the desk's clock in the
    /// tests, within the 10 minutes the registry holds a command.
    const WAIT: i64 = (T as i64 + 300) * 1000;

    struct Device {
        api: Client,
        device: DeviceKey,
        signing: SigningKey,
        home: PathBuf,
    }

    struct Who {
        chain: Chain,
        keys: UserKeys,
        user: String,
        name: &'static str,
        email: String,
        d: Device,
    }

    impl Who {
        fn me(&self) -> Me<'_> {
            Me { api: &self.d.api, chain: &self.chain, epoch: 1, device: self.d.device.id(), signing: &self.d.signing, keys: &self.keys, user: self.user.clone(), name: self.name.into(), home: &self.d.home }
        }
    }

    struct World {
        _registry: gruntas_devregistry::Running,
        url: String,
        ws: String,
        maya: Who,
        dana: Who,
        eve: Who,
        sessions: PathBuf,
        root: PathBuf,
        /// Each request the desk started: its session, instance and user.
        started: Mutex<Vec<(String, String, String)>>,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// A person with one machine, `machine`, on the stand-in at `url`.
    fn person(url: &str, root: &std::path::Path, name: &'static str, machine: &str) -> Who {
        // Kept in its home as gruntas keeps a device's keys, so what reads
        // them there (`fleet::Registry`) finds them.
        let home = root.join(format!("{name}-{machine}"));
        std::fs::create_dir_all(&home).unwrap();
        let store = gruntas_client::keystore::Keystore::new(&home);
        let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
        let subject = Subject { kind: Kind::Device, name: machine.into(), os: "linux".into(), device: device.public(), signing: signing.public() };
        let (chain, start) = Chain::start(subject, &signing, None, T).unwrap();
        let own = SigningKey::from_secret(&*signing.secret_bytes()).unwrap();
        let api = Client::new(url, &format!("krowk_sk_cl04{name}#{machine}")).signed_by(DeviceSigner::new(device.id(), own).shared());
        let entries = start.entries.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        api.init_device_list(&ListPost { entries, links: Vec::new(), wraps: vec![(device.id().to_string(), hex(&start.newest.wrap_to(&device.public()).unwrap()))], start_over: false }).unwrap();
        let key = api.verify_key().unwrap();
        Who { chain, keys: UserKeys::new(start.newest, []).unwrap(), user: key.user_id, name, email: key.email, d: Device { api, device, signing, home } }
    }

    /// Maya's workspace with Dana joined by code, and Maya's desk shared
    /// with its default cluster on its `work-api` account.
    fn world(test: &str) -> World {
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", registry.url());
        let root = std::env::temp_dir().join(format!("gruntas-cl04-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let maya = person(&url, &root, "maya", "desk");
        let dana = person(&url, &root, "dana", "laptop");
        let eve = person(&url, &root, "eve", "box");
        let ws = maya.d.api.verify_key().unwrap().workspace;
        for who in [&dana, &eve] {
            maya.d.api.invite_member(&ws, &who.email).unwrap();
        }
        assert!(matches!(people::open(&maya.me(), &ws, "owner", T).unwrap(), State::Pinned(_)));
        let member = maya.d.api.members(&ws).unwrap().into_iter().find(|m| m.user_id == dana.user).unwrap();
        let fast = Timing { poll: Duration::from_millis(20), wait: Duration::from_secs(20) };
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::scope(|s| {
            let admin = s.spawn(|| people::invite(&maya.me(), &ws, &member, |c| tx.send(c.to_string()).unwrap(), &fast, T + 10));
            let code = PairingCode::parse(&rx.recv().unwrap()).unwrap();
            people::join(&dana.me(), code, None, &fast).unwrap();
            admin.join().unwrap().unwrap();
        });
        let mut sharing = Sharing::default();
        sharing.shareable.insert("work-api".into());
        sharing.set(&ws, "default", 1, true);
        sharing.save(&maya.d.home).unwrap();
        let sessions = maya.d.home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        World { _registry: registry, url, ws, maya, dana, eve, sessions, root, started: Mutex::default() }
    }

    fn instance(name: &str, kind: &str) -> AnnouncedInstance {
        AnnouncedInstance { name: name.into(), kind: kind.into(), ready: true, state: "ready".into(), fix: None, models: vec![MODEL.into()], limit: None }
    }

    /// The desk now: accepting, on mains, a shareable API-key account and
    /// a subscription login that is never shared, 4 agent slots.
    fn desk_now(now: u64) -> Now {
        Now { now, accepting: true, on_battery: false, instances: vec![instance("work-api", "claude"), instance("claude:personal", "claude")], agent_slots: 4, in_use: 0, frozen: Vec::new(), ended: Vec::new() }
    }

    fn uuid(raw: &[u8; 16]) -> String {
        let h = hex(raw);
        format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
    }

    /// A session Dana's laptop makes for the desk to host: its key wrapped
    /// under Dana's user key and signed by her laptop.
    fn grant(who: &Who) -> (SessionGrant, [u8; 16]) {
        // A UUIDv7's shape, as the daemon's session ids have.
        let mut raw: [u8; 16] = e2e::random();
        raw[6] = 0x70 | (raw[6] & 0x0f);
        raw[8] = 0x80 | (raw[8] & 0x3f);
        let keys = SessionKeys::from(SessionKey::generate());
        let wrapped = e2e::seal_session_keys(&keys, &raw, &who.keys, who.chain.generation()).unwrap();
        let signature = session_record::sign(&raw, &wrapped, session_record::SEAL_USER, who.keys.newest(), &who.d.signing).unwrap();
        (SessionGrant { session: uuid(&raw), key: hex(keys.current().as_bytes()), wrapped: hex(&wrapped), signature: hex(&signature) }, raw)
    }

    fn run(who: &Who, ws: &str, harness: &str) -> (TeammateRun, [u8; 16]) {
        let (grant, raw) = grant(who);
        let job = JobRef { session: grant.session.clone(), transport: "job-1".into(), key: "00".repeat(32) };
        (TeammateRun { workspace: ws.into(), origin: "github.com/acme/app".into(), harness: harness.into(), model: MODEL.into(), job, budget: Default::default(), not_after_ms: WAIT, grant }, raw)
    }

    impl World {
        fn host(&self) -> Host<'_> {
            let m = &self.maya;
            Host { api: &m.d.api, home: &m.d.home, sessions: &self.sessions, device: &m.d.device, signing: &m.d.signing, chain: &m.chain, keys: &m.keys, user: &m.user, name: "desk", owner: "Maya" }
        }

        /// The desk's list, as it reads it now.
        fn list(&self) -> PeopleList {
            teammates::list(&self.host(), &self.ws).unwrap()
        }

        /// `who` sends `req` to the desk over the link, through the
        /// stand-in; the desk answers it at `now`; `who` opens the answer.
        /// None when the desk does not answer.
        fn ask(&self, who: &Who, req: &Request, now: &Now, revocations: &Mutex<Revocations>, deliver: teammates::Deliver<'_>) -> Option<HostAnswer> {
            // Dana's side: the desk's key from Maya's device list, whose
            // root her pinned people list holds for Maya.
            let maya = people::member_chain(&who.d.api, &self.ws, &self.maya.user).unwrap();
            if let Ok(State::Pinned(l)) = people::read(&who.me(), &self.ws) {
                assert_eq!(l.person(&maya.root()).map(|p| p.user.as_str()), Some(self.maya.user.as_str()), "Dana reaches Maya's desk only through the list");
            }
            let desk = maya.devices().iter().find(|d| d.name == "desk").unwrap().clone();
            let id = uuid(&e2e::random());
            let sealed = teammate::seal_request(req, &self.ws, &id, &who.d.device.id(), &who.d.signing, &desk.device).unwrap();
            who.d.api.send_teammate_command(&self.ws, &desk.id().to_string(), &id, &sealed).unwrap();
            let d = self.delivered(&id);
            assert_eq!((d.workspace.as_str(), d.user.as_str()), (self.ws.as_str(), who.user.as_str()));
            let answered = self.answer(&d, now, revocations, deliver)?;
            let state = who.d.api.host_command(&desk.id().to_string(), &id).unwrap();
            let opened = teammate::open_answer(&state.answer.unwrap(), &self.ws, &id, &desk.id(), &who.d.device, &maya).unwrap();
            assert_eq!(opened, answered, "the answer Dana opens is the one the desk gave");
            Some(opened)
        }

        /// The desk's presence refresh: what the stand-in delivers it.
        fn delivered(&self, id: &str) -> DeliveredCommand {
            let presence = e2e::seal_to_person(&self.maya.keys, 1, Label::Presence, b"cl04", b"{}").unwrap();
            self.maya.d.api.put_presence(&presence, 30).unwrap().commands.into_iter().find(|c| c.id == id).expect("delivered to the desk")
        }

        /// The desk answers `d` and sends the answer.
        fn answer(&self, d: &DeliveredCommand, now: &Now, revocations: &Mutex<Revocations>, deliver: teammates::Deliver<'_>) -> Option<HostAnswer> {
            let (answer, sealed) = self.judge(d, now, revocations, deliver)?;
            self.maya.d.api.answer_host_command(&d.id, &sealed).unwrap();
            Some(answer)
        }

        /// What the desk makes of `d`, as a hostile registry delivers it.
        fn judge(&self, d: &DeliveredCommand, now: &Now, revocations: &Mutex<Revocations>, deliver: teammates::Deliver<'_>) -> Option<(HostAnswer, Vec<u8>)> {
            let api = &self.maya.d.api;
            let sender = |ws: &str, user: &str| people::member_chain(api, ws, user);
            let start = |h: &teammates::Hosting| {
                self.started.lock().unwrap().push((h.run.grant.session.clone(), h.admitted.instance.clone(), h.user.clone()));
                HostAnswer::Started { session_id: h.run.grant.session.clone() }
            };
            teammates::answer(&self.host(), d, now, revocations, &sender, deliver, &start)
        }

        /// Maya's desk signs `change` onto the list.
        fn sign(&self, change: Change, at: u64) {
            let l = self.list();
            let by = Signer { root: self.maya.chain.root(), device_seq: self.maya.chain.head().seq, device: self.maya.d.device.id() };
            let e = l.next_entry(change, by, at).sign(&self.maya.d.signing).unwrap();
            self.maya.d.api.append_people(&self.ws, &[(&e.bytes, &e.signature)]).unwrap();
        }
    }

    fn nobody(_: &str, _: gruntas_harness::sync::god::inbox::Steer) -> HostAnswer {
        panic!("nothing is delivered to a session for a refused request")
    }

    fn code(a: &HostAnswer) -> &str {
        match a {
            HostAnswer::Refused { code, .. } => code,
            _ => "",
        }
    }

    #[test]
    fn cl04_a_teammates_delegated_task_runs_on_the_owners_shareable_instance_readable_by_the_teammate_not_the_owner()
     {
        let w = world("runs");
        let now = desk_now(T + 100);
        let (task, raw) = run(&w.dana, &w.ws, "claude");
        // Admitted on the shareable API-key account, never the
        // subscription login that serves the same model.
        let read = teammates::read(Some(w.list()), &Sharing::load(&w.maya.d.home).unwrap(), &w.ws, &now);
        let dana = people::member_chain(&w.maya.d.api, &w.ws, &w.dana.user).unwrap();
        let admitted = teammate::admit(&read.machine(&w.host(), &w.ws, &now), &Asker { chain: &dana, user: &w.dana.user }, &task, false).unwrap();
        let named = w.list().person(&w.dana.chain.root()).unwrap().name.clone();
        assert_eq!((admitted.instance.as_str(), admitted.name.as_str(), admitted.root), ("work-api", named.as_str(), w.dana.chain.root()));
        // Over the link, through the stand-in, end to end.
        let answer = w.ask(&w.dana, &Request::Run(Box::new(task.clone())), &now, &Mutex::default(), &nobody).unwrap();
        assert_eq!(answer, HostAnswer::Started { session_id: task.grant.session.clone() }, "started under the grant's session");
        assert_eq!(*w.started.lock().unwrap(), [(task.grant.session.clone(), "work-api".to_string(), w.dana.user.clone())]);

        // The desk hosts the session under the grant: what it seals opens
        // under Dana's user key and never under Maya's.
        let key = task.grant.key().unwrap();
        let mut sealer = ChunkSealer::new(&SessionKeys::from(key), raw, 0, [0; 32], 0);
        let chunk = sealer.seal(b"the teammate's transcript", true).unwrap();
        let wrapped = e2e::unhex(&task.grant.wrapped).unwrap();
        let hers = e2e::unwrap_session_keys(&wrapped, &raw, &w.dana.keys).unwrap();
        assert_eq!(ChunkReader::new(&hers, raw).open(&chunk).unwrap(), b"the teammate's transcript");
        assert!(e2e::unwrap_session_keys(&wrapped, &raw, &w.maya.keys).is_err(), "the owner's user key opens nothing of it");
        let signature = e2e::unhex(&task.grant.signature).unwrap();
        session_record::verify(&raw, &wrapped, session_record::SEAL_USER, w.dana.d.device.id(), &signature, &w.dana.chain, session_record::Signer::Listed).unwrap();
        assert!(session_record::verify(&raw, &wrapped, session_record::SEAL_USER, w.dana.d.device.id(), &signature, &w.maya.chain, session_record::Signer::Listed).is_err());
        // The link's bytes were the desk's alone: Eve's device opens
        // nothing sealed to it, and the grant never prints its key.
        assert!(!format!("{:?}", task.grant).contains(&task.grant.key));

        // When the turn ends the owner's ledger has who and how much.
        let hosted = Hosted { teammate: hex(&w.dana.chain.root()), user: w.dana.user.clone(), name: "dana".into(), workspace: w.ws.clone(), instance: admitted.instance.clone(), reach: Vec::new() };
        teammates::host(&w.sessions, &task.grant.session, &hosted).unwrap();
        let mut spend = gruntas_harness::budget::Spend { known_usd: 0.25, ..Default::default() };
        spend.usage.input_tokens = 1200;
        spend.usage.output_tokens = 300;
        teammates::turn_ended(&w.maya.d.home, &w.sessions, &task.grant.session, &spend);
        teammates::turn_ended(&w.maya.d.home, &w.sessions, "00000000-0000-7000-8000-000000000000", &spend);
        let ledger = gruntas_harness::spend::read(&w.maya.d.home).unwrap();
        assert_eq!(ledger.len(), 1, "the owner's own turns are never on it");
        assert_eq!((ledger[0].teammate.as_str(), ledger[0].instance.as_str(), ledger[0].input, ledger[0].output), (hex(&w.dana.chain.root()).as_str(), "work-api", 1200, 300));
    }

    #[test]
    fn cl04_each_failed_admission_condition_refuses_before_start_with_its_reason() {
        let w = world("refuse");
        let list = w.list();
        let sharing = Sharing::load(&w.maya.d.home).unwrap();
        let dana = people::member_chain(&w.maya.d.api, &w.ws, &w.dana.user).unwrap();
        let eve = people::member_chain(&w.maya.d.api, &w.ws, &w.eve.user).unwrap();
        let (task, _) = run(&w.dana, &w.ws, "claude");
        let h = w.host();
        let judge = |now: &Now, list: Option<PeopleList>, chain: &Chain, user: &str, task: &TeammateRun, revoked: bool| {
            let read = teammates::read(list, &sharing, &w.ws, now);
            teammate::admit(&read.machine(&h, &w.ws, now), &Asker { chain, user }, task, revoked).map(|a| a.instance)
        };
        let ok = desk_now(T + 100);
        assert_eq!(judge(&ok, Some(list.clone()), &dana, &w.dana.user, &task, false), Ok("work-api".into()));
        let refused = |r: Result<String, (Refusal, String)>| r.unwrap_err();
        // 1. On the pinned, fresh list, a member still, in a cluster here.
        assert_eq!(refused(judge(&ok, None, &dana, &w.dana.user, &task, false)).0, Refusal::NoList);
        let stale = refused(judge(&desk_now(T + 8 * 24 * 3600), Some(list.clone()), &dana, &w.dana.user, &task, false));
        assert_eq!(stale.0, Refusal::ListStale);
        assert!(stale.1.starts_with("desk hasn't heard from"), "{}", stale.1);
        assert_eq!(refused(judge(&ok, Some(list.clone()), &eve, &w.eve.user, &task, false)).0, Refusal::NotOnList);
        let ended = Now { ended: vec![w.dana.user.clone()], ..desk_now(T + 100) };
        assert_eq!(refused(judge(&ended, Some(list.clone()), &dana, &w.dana.user, &task, false)).0, Refusal::NotOnList);
        let mut design = sharing.clone();
        design.clusters.clear();
        design.set(&w.ws, "design", 1, true);
        let read = teammates::read(Some(list.clone()), &design, &w.ws, &ok);
        let r = teammate::admit(&read.machine(&h, &w.ws, &ok), &Asker { chain: &dana, user: &w.dana.user }, &task, false).unwrap_err();
        assert_eq!(r, (Refusal::NotInCluster, "desk isn't in a cluster you're in — yours: gruntas cluster".into()));
        let frozen = Now { frozen: vec!["default".into()], ..desk_now(T + 100) };
        assert_eq!(refused(judge(&frozen, Some(list.clone()), &dana, &w.dana.user, &task, false)).0, Refusal::NotInCluster, "a cluster frozen by the registry's word takes no new task");
        // 2. Signed on the device list the list pins for them.
        assert_eq!(refused(judge(&ok, Some(list.clone()), &eve, &w.dana.user, &task, false)).0, Refusal::DeviceNotListed);
        // 3. Accepting, on mains.
        let off = Now { accepting: false, ..desk_now(T + 100) };
        assert_eq!(refused(judge(&off, Some(list.clone()), &dana, &w.dana.user, &task, false)), (Refusal::NotAccepting, "desk isn't taking tasks now — Maya can turn it on: gruntas server accept on".into()));
        let battery = Now { on_battery: true, ..desk_now(T + 100) };
        assert_eq!(refused(judge(&battery, Some(list.clone()), &dana, &w.dana.user, &task, false)).0, Refusal::OnBattery);
        // 4. A shareable instance serves the harness and model: a codex
        // task, or a desk with only its subscription, finds none.
        let (codex, _) = run(&w.dana, &w.ws, "codex");
        let none = refused(judge(&ok, Some(list.clone()), &dana, &w.dana.user, &codex, false));
        assert_eq!(none.0, Refusal::NoShareable);
        assert_eq!(none.1, format!("desk has no account teammates can use for codex {MODEL} — Maya can add one: gruntas cluster join default --account <api-key account>"));
        let subscription_only = Now { instances: vec![instance("claude:personal", "claude")], ..desk_now(T + 100) };
        assert_eq!(refused(judge(&subscription_only, Some(list.clone()), &dana, &w.dana.user, &task, false)).0, Refusal::NoShareable);
        // 5. The teammate slot cap has room: half of 4, rounded up.
        let full = Now { in_use: 2, ..desk_now(T + 100) };
        assert_eq!(refused(judge(&full, Some(list.clone()), &dana, &w.dana.user, &task, false)), (Refusal::SlotsFull, "desk has no room for teammates (2 of 2 in use) — it frees up when a task ends".into()));
        assert_eq!(refused(judge(&ok, Some(list.clone()), &dana, &w.dana.user, &task, true)).0, Refusal::Revoked);

        // Over the link, a refusal reaches Dana with its reason, and
        // nothing started: the desk hosts no session.
        let answer = w.ask(&w.dana, &Request::Run(Box::new(task)), &full, &Mutex::default(), &nobody).unwrap();
        assert_eq!(code(&answer), "teammate_slots_full");
        assert_eq!(std::fs::read_dir(&w.sessions).unwrap().count(), 0, "refused before a session starts");
    }

    #[test]
    fn cl04_the_stand_in_asserting_a_non_member_or_a_device_not_on_their_list_is_refused() {
        let w = world("hostile");
        let now = desk_now(T + 100);
        // Eve is a member by the registry's word, and not on the list.
        let (task, _) = run(&w.eve, &w.ws, "claude");
        let answer = w.ask(&w.eve, &Request::Run(Box::new(task)), &now, &Mutex::default(), &nobody).unwrap();
        assert_eq!(code(&answer), "not_on_people_list", "{answer:?}");

        let maya = people::member_chain(&w.eve.d.api, &w.ws, &w.maya.user).unwrap();
        let desk = maya.devices()[0].device;
        let (task, _) = run(&w.dana, &w.ws, "claude");
        let req = Request::Run(Box::new(task));
        let forged = |from: &Who, user: &str| {
            let id = uuid(&e2e::random());
            let sealed = teammate::seal_request(&req, &w.ws, &id, &from.d.device.id(), &from.d.signing, &desk).unwrap();
            DeliveredCommand { id, from: from.d.device.id().to_string(), sealed, created_at: String::new(), workspace: w.ws.clone(), user: user.into() }
        };
        // The registry says Eve's device's request is Dana's: Eve's device
        // is not on Dana's list, so it does not open and is not answered.
        assert_eq!(w.judge(&forged(&w.eve, &w.dana.user), &now, &Mutex::default(), &nobody), None);
        // The registry names Dana's genuine request as Eve's: Dana's device
        // is not on Eve's list either.
        assert_eq!(w.judge(&forged(&w.dana, &w.eve.user), &now, &Mutex::default(), &nobody), None);
        // Bytes moved to another workspace, or given another sender, do not open.
        let mut moved = forged(&w.dana, &w.dana.user);
        moved.workspace = "another".into();
        assert_eq!(w.judge(&moved, &now, &Mutex::default(), &nobody), None);
        let mut relabelled = forged(&w.dana, &w.dana.user);
        relabelled.from = w.eve.d.device.id().to_string();
        assert_eq!(w.judge(&relabelled, &now, &Mutex::default(), &nobody), None);
        // Held back past the time Dana stopped waiting: refused, not run.
        let (mut late, _) = run(&w.dana, &w.ws, "claude");
        late.not_after_ms = i64::try_from(T).unwrap() * 1000;
        assert_eq!(code(&w.ask(&w.dana, &Request::Run(Box::new(late)), &now, &Mutex::default(), &nobody).unwrap()), "bad_request");
        let (mut far, _) = run(&w.dana, &w.ws, "claude");
        far.not_after_ms = i64::MAX;
        assert_eq!(code(&w.ask(&w.dana, &Request::Run(Box::new(far)), &now, &Mutex::default(), &nobody).unwrap()), "bad_request", "no request waits longer than the registry holds it");
        let late_steer = Request::Interrupt { session: "00000001-0000-7000-8000-000000000000".into(), not_after_ms: 0 };
        assert_eq!(code(&w.ask(&w.dana, &late_steer, &now, &Mutex::default(), &nobody).unwrap()), "bad_request");
        // A task naming another workspace than the one it came under.
        let (mut elsewhere, _) = run(&w.dana, &w.ws, "claude");
        elsewhere.workspace = "another".into();
        assert_eq!(code(&w.ask(&w.dana, &Request::Run(Box::new(elsewhere)), &now, &Mutex::default(), &nobody).unwrap()), "bad_request");
        // A cut of Dana's device list older than the people list's floor
        // for her, or than one the desk has verified, is refused.
        let l = w.list();
        let mut floor = l.person(&w.dana.chain.root()).unwrap().clone();
        floor.device_seq += 1;
        assert!(floor.device_seq > w.dana.chain.head().seq);
        let dana = people::member_chain(&w.maya.d.api, &w.ws, &w.dana.user).unwrap();
        let sharing = Sharing::load(&w.maya.d.home).unwrap();
        let read = teammates::read(Some(l.clone()), &sharing, &w.ws, &now);
        let host = w.host();
        let m = read.machine(&host, &w.ws, &now);
        assert!(teammate::member(&m, &Asker { chain: &dana, user: &w.dana.user }).is_ok());
        let heads = w.maya.d.home.join("teammates/heads.json");
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(&heads).unwrap()).unwrap();
        assert_eq!(held[hex(&w.dana.chain.root())], serde_json::json!(w.dana.chain.head().seq), "the desk keeps the head it verified");
        std::fs::write(&heads, serde_json::json!({ hex(&w.dana.chain.root()): w.dana.chain.head().seq + 1 }).to_string()).unwrap();
        assert_eq!(w.judge(&forged(&w.dana, &w.dana.user), &now, &Mutex::default(), &nobody), None, "an older cut than the desk saw is not answered");
        std::fs::remove_file(&heads).unwrap();

        // Untouched, the same request is admitted as far as hosting.
        let genuine = w.judge(&forged(&w.dana, &w.dana.user), &now, &Mutex::default(), &nobody).unwrap().0;
        assert_eq!(code(&genuine), "", "started: {genuine:?}");
        assert!(matches!(genuine, HostAnswer::Started { .. }));
    }

    #[test]
    fn cl04_the_teammate_steers_and_interrupts_their_own_session_and_nobody_elses_at_every_steer_setting()
     {
        let w = world("steer");
        let now = desk_now(T + 100);
        let session = |n: u8| format!("0000000{n}-0000-7000-8000-000000000000");
        let (hers, lees, owners) = (session(1), session(2), session(3));
        let hosted = |root: &[u8; 32], name: &str| Hosted { teammate: hex(root), user: String::new(), name: name.into(), workspace: w.ws.clone(), instance: "work-api".into(), reach: Vec::new() };
        teammates::host(&w.sessions, &hers, &hosted(&w.dana.chain.root(), "dana")).unwrap();
        teammates::host(&w.sessions, &lees, &hosted(&[7; 32], "lee")).unwrap();
        let reached = RefCell::new(Vec::new());
        let deliver = |s: &str, _steer: gruntas_harness::sync::god::inbox::Steer| {
            reached.borrow_mut().push(s.to_string());
            HostAnswer::Delivered { session: s.to_string() }
        };
        for setting in ["children", "attended", "any"] {
            std::fs::write(w.maya.d.home.join("config.json"), format!(r#"{{"steer":"{setting}"}}"#)).unwrap();
            reached.borrow_mut().clear();
            let r = Mutex::default();
            let message = |s: &str| Request::Message { session: s.into(), text: "use the staging db".into(), not_after_ms: WAIT };
            let interrupt = |s: &str| Request::Interrupt { session: s.into(), not_after_ms: WAIT };
            assert_eq!(w.ask(&w.dana, &message(&hers), &now, &r, &deliver), Some(HostAnswer::Delivered { session: hers.clone() }), "{setting}");
            assert_eq!(w.ask(&w.dana, &interrupt(&hers), &now, &r, &deliver), Some(HostAnswer::Delivered { session: hers.clone() }), "{setting}");
            for other in [&lees, &owners] {
                for req in [message(other), interrupt(other)] {
                    let a = w.ask(&w.dana, &req, &now, &r, &deliver).unwrap();
                    assert_eq!(code(&a), "not_your_session", "{setting}: {a:?}");
                }
            }
            // Eve, not on the list, reaches nothing, her own or not.
            assert_eq!(code(&w.ask(&w.eve, &message(&hers), &now, &r, &deliver).unwrap()), "not_on_people_list");
            assert_eq!(*reached.borrow(), vec![hers.clone(), hers.clone()], "{setting}: only Dana's own session was reached");
        }
        // The owner's own devices reach no teammate's session there.
        let h = teammates::hosted(&w.sessions, &hers).unwrap();
        assert_eq!(code(&teammates::not_the_owners(&hers, &h)), "teammate_session");
        assert!(teammates::hosted(&w.sessions, &owners).is_none(), "the owner's own session is the owner's");
    }

    #[test]
    fn cl04_on_removal_no_new_turn_starts_and_a_running_turn_stops_at_the_10_minute_window_on_a_test_clock_and_the_log_says_so()
     {
        let w = world("revoke");
        let session = "00000001-0000-7000-8000-000000000000".to_string();
        teammates::host(&w.sessions, &session, &Hosted { teammate: hex(&w.dana.chain.root()), user: w.dana.user.clone(), name: "dana".into(), workspace: w.ws.clone(), instance: "work-api".into(), reach: Vec::new() }).unwrap();
        let running = vec![(Turn { session: session.clone(), teammate: w.dana.chain.root(), name: "dana".into() }, w.dana.user.clone())];
        let stopped = RefCell::new(Vec::new());
        let interrupt = |s: &str| stopped.borrow_mut().push(s.to_string());
        let sharing = Sharing::load(&w.maya.d.home).unwrap();
        let h = w.host();
        let sweep = |r: &Mutex<Revocations>, list: PeopleList, now: &Now| {
            let read = teammates::read(Some(list), &sharing, &w.ws, now);
            teammates::stop_due(&read.machine(&h, &w.ws, now), &mut r.lock().unwrap(), &running, &interrupt)
        };

        // On the list: nothing is stopped, however long the turn runs.
        let r = Mutex::default();
        assert!(sweep(&r, w.list(), &desk_now(T + 100)).is_empty());
        assert!(sweep(&r, w.list(), &desk_now(T + 100 + 3600)).is_empty());

        // Maya removes Dana from the people list at T + 200.
        let before = w.list();
        let removed_at = T + 200;
        w.sign(Change::Remove(w.dana.chain.root()), removed_at);
        let list = w.list();
        assert!(list.person(&w.dana.chain.root()).is_none());
        let now = desk_now(removed_at);
        assert!(sweep(&r, list.clone(), &now).is_empty(), "seen removed now: the window starts");
        assert_eq!(r.lock().unwrap().since(&w.dana.chain.root()), Some(removed_at));

        // No new turn of hers starts, nor does she reach the running one.
        let (task, _) = run(&w.dana, &w.ws, "claude");
        assert_eq!(code(&w.ask(&w.dana, &Request::Run(Box::new(task)), &now, &r, &nobody).unwrap()), "not_on_people_list");
        assert_eq!(code(&w.ask(&w.dana, &Request::Message { session: session.clone(), text: "go on".into(), not_after_ms: WAIT }, &now, &r, &nobody).unwrap()), "not_on_people_list");

        // A minute short of the window the turn runs on; at it, it is
        // stopped, and the log says so.
        assert!(sweep(&r, list.clone(), &desk_now(removed_at + 599)).is_empty());
        assert!(stopped.borrow().is_empty());
        let said = sweep(&r, list.clone(), &desk_now(removed_at + 600));
        assert_eq!(*stopped.borrow(), vec![session.clone()]);
        assert_eq!(said, vec![format!("stopped dana's running turn in session {session}: their access to {} ended 10 minutes ago, and the turn had not finished", w.ws)]);

        // The registry's word that her membership ended does the same,
        // with no signature, on a list that still has her: dropping access
        // only narrows.
        assert!(before.person(&w.dana.chain.root()).is_some());
        stopped.borrow_mut().clear();
        let by_registry = Mutex::default();
        let ended = |at: u64| Now { ended: vec![w.dana.user.clone()], ..desk_now(at) };
        assert!(sweep(&by_registry, before.clone(), &ended(T + 1000)).is_empty());
        assert_eq!(sweep(&by_registry, before.clone(), &ended(T + 1600)).len(), 1);

        // A registry withholding her removal holds the list back, and the
        // list goes stale: a loss too, so the turn stops 10 minutes after
        // the 7 days, never later (D8).
        stopped.borrow_mut().clear();
        let withheld = Mutex::default();
        let stale_at = T + 10 + 7 * 24 * 3600 + 1;
        assert!(sweep(&withheld, before.clone(), &desk_now(stale_at - 2)).is_empty());
        assert!(sweep(&withheld, before.clone(), &desk_now(stale_at)).is_empty());
        assert_eq!(sweep(&withheld, before, &desk_now(stale_at + 600)).len(), 1);
        assert_eq!(*stopped.borrow(), vec![session]);
    }

    /// CL05: Dana's `gruntas_delegate` with `host: "cluster:default"`, as
    /// her machine's fleet reads the stand-in: Maya's desk's copy for its
    /// teammates opened, placement picking the desk, and the task sent to
    /// it over the link between their devices, sealed to the desk and
    /// answered by it.
    #[test]
    fn cl05_gruntas_delegate_with_host_cluster_default_places_on_a_teammates_machine_on_the_stand_in()
     {
        use gruntas_client::host_command::RunTask;
        use gruntas_client::presence::{AnnouncedRepository, Announcement, Capacity, ClusterRef, Slots, Teammates};
        use gruntas_client::protocol::ModelRef;
        use gruntas_harness::sync::announce::Announcer;
        use gruntas_harness::sync::fleet::Registry;
        use gruntas_harness::sync::placement::{choose_with, Ask, Fleet, HostPin, Pick};
        use gruntas_harness::sync::team;

        let w = world("cl05-delegate");
        let now = jiff::Timestamp::now().as_second() as u64;
        // The desk's copy for its teammates in its default cluster, sealed
        // to the devices of the people in it with Maya: Dana's laptop.
        let l = w.list();
        let clusters = vec![ClusterRef { workspace: w.ws.clone(), cluster: "default".into() }];
        let to = team::recipients(&w.maya.d.api, &l, &w.maya.chain.root(), &clusters);
        assert_eq!(to.iter().map(|d| d.id()).collect::<Vec<_>>(), vec![w.dana.d.device.id()], "sealed to Dana's laptop alone");
        let capacity = Capacity { cores: 8, load_1m: 0.5, free_memory: 16 << 30, build_slots: Slots { in_use: 0, total: 4 }, agent_slots: Slots { in_use: 0, total: 4 } };
        let offer = Teammates { owner: hex(&w.maya.chain.root()), clusters, shareable: vec!["work-api".into()], slots: Slots { in_use: 0, total: 2 }, spend: Vec::new(), people_list_at: now };
        let copy = Announcement { device: w.maya.d.device.id().to_string(), name: "desk".into(), os: "linux".into(), version: "dev".into(), online_since_ms: 0, instances: vec![instance("work-api", "claude")], directories: Vec::new(), sessions: Vec::new(), capacity: Some(capacity), repositories: vec![AnnouncedRepository { directory: String::new(), origin: "github.com/acme/app".into() }], accepting: true, not_accepting_reason: None, steer: None, form: None, capabilities: Vec::new(), assistant_record: 0, teammates: Some(offer) };
        team::publish(&w.maya.d.api, &w.ws, &copy, &w.maya.d.device.id(), &w.maya.d.signing, &to, 60).unwrap();

        // Dana's fleet, as her daemon builds it, with her home's keys and
        // pinned people list.
        let d = &w.dana;
        let signer = SigningKey::from_secret(&*d.d.signing.secret_bytes()).unwrap();
        let api = Client::new(&w.url, "krowk_sk_cl04dana#laptop").signed_by(DeviceSigner::new(d.d.device.id(), signer).shared());
        let f = Registry::new(Announcer { api: std::sync::Arc::new(api), keys: UserKeys::new(d.keys.newest().clone(), []).unwrap(), chain: d.chain.clone(), device: d.d.device.id() }).with_home(d.d.home.clone());
        let (t, machines) = f.team(&w.root);
        assert_eq!(machines.iter().map(|m| (m.announcement.name.as_str(), m.teammate.as_ref().map(|t| t.user.as_str()))).collect::<Vec<_>>(), vec![("desk", Some(w.maya.user.as_str()))]);
        let model = ModelRef { instance: "anthropic".into(), model: MODEL.into() };
        let pin = HostPin::parse("cluster:default").unwrap();
        let ask = Ask { origin: "github.com/acme/app", clone_url: "https://github.com/acme/app.git", model: &model, host: Some(&pin) };
        let choice = choose_with(&machines, &ask, &t).unwrap();
        let Some(Pick::There(i)) = choice.picks.first() else { panic!("{choice:?}") };
        assert_eq!(machines[*i].announcement.name, "desk");

        // Sent over the link while the desk answers it, as its presence
        // refresh is delivered it.
        let job = JobRef { session: "s".into(), transport: "job-1".into(), key: "00".repeat(32) };
        let task = RunTask { origin: "github.com/acme/app".into(), model: model.clone(), job, budget: Default::default(), requested_by: d.d.device.id().to_string(), sending_session: None, permission_mode: None, not_after_ms: WAIT };
        // It hosts the task (CL04b), so unpinned placement sends to it too.
        assert!(f.sends_to_teammates());
        // A device list the pinned people list does not root is never
        // sealed to: a registry swapping the desk's key gets nothing.
        let mut forged = machines[*i].clone();
        forged.teammate.as_mut().unwrap().root = [7; 32];
        let refused = f.send_teammate_run(&forged, &RunTask { origin: String::new(), model: model.clone(), job: JobRef { session: "s".into(), transport: "t".into(), key: "00".repeat(32) }, budget: Default::default(), requested_by: String::new(), sending_session: None, permission_mode: None, not_after_ms: WAIT }, Duration::from_secs(1)).unwrap_err();
        assert!(refused.contains("as the people list has it"), "{refused}");
        let answer = std::thread::scope(|s| {
            let sent = s.spawn(|| f.send_teammate_run(&machines[*i], &task, Duration::from_secs(20)));
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let delivered = loop {
                let presence = e2e::seal_to_person(&w.maya.keys, 1, Label::Presence, b"cl05", b"{}").unwrap();
                if let Some(c) = w.maya.d.api.put_presence(&presence, 30).unwrap().commands.into_iter().find(|c| !c.workspace.is_empty()) {
                    break c;
                }
                assert!(std::time::Instant::now() < deadline, "the desk was never delivered Dana's task");
                std::thread::sleep(Duration::from_millis(50));
            };
            assert_eq!((delivered.workspace.as_str(), delivered.user.as_str()), (w.ws.as_str(), w.dana.user.as_str()));
            let given = w.answer(&delivered, &desk_now(T + 100), &Mutex::default(), &nobody).expect("the desk answers");
            let opened = sent.join().unwrap().unwrap().expect("Dana's laptop reads the answer");
            assert_eq!(opened, given, "the answer Dana opens is the one the desk gave");
            opened
        });
        // Admitted on the shared account, and started there as Dana's
        // session under her grant (CL04b).
        let HostAnswer::Started { session_id } = &answer else { panic!("{answer:?}") };
        let started = w.started.lock().unwrap().clone();
        assert_eq!(started.iter().map(|(s, i, u)| (s.as_str(), i.as_str(), u.as_str())).collect::<Vec<_>>(), vec![(session_id.as_str(), "work-api", w.dana.user.as_str())]);
    }
}

/// CL05 — Place work on teammates' machines with `--on cluster:`. The
/// placement tests run `placement::choose_with` on candidates alone: this
/// machine, the person's own others, and teammates' shared machines as
/// their teammates' copies (`presence::open_from_teammate`) give them.
mod cl05 {
    use gruntas_client::presence::{AnnouncedInstance, AnnouncedRepository, Announcement, Capacity, ClusterRef, NotAccepting, Slots, Teammates};
    use gruntas_client::protocol::ModelRef;
    use gruntas_harness::sync::placement::{choose_with, lines, teammate_ruled_out, Ask, Candidate, Choice, HostPin, Pick, Team, Teammate};

    const ORIGIN: &str = "github.com/acme/app";
    const URL: &str = "https://github.com/acme/app.git";
    const NOW: u64 = 1_790_000_000;
    const DAY: u64 = 24 * 60 * 60;

    fn model() -> ModelRef {
        ModelRef { instance: "anthropic".into(), model: "claude-sonnet-5-5".into() }
    }

    fn announcement(name: &str, instance: &str) -> Announcement {
        let capacity = Capacity { cores: 8, load_1m: 1.0, free_memory: 16 << 30, build_slots: Slots { in_use: 0, total: 4 }, agent_slots: Slots { in_use: 0, total: 8 } };
        let i = AnnouncedInstance { name: instance.into(), kind: "anthropic".into(), ready: true, state: "ready".into(), fix: None, models: vec!["claude-sonnet-5-5".into()], limit: None };
        Announcement { device: format!("{name}-id"), name: name.into(), os: "linux".into(), version: "dev".into(), online_since_ms: 0, instances: vec![i], directories: Vec::new(), sessions: Vec::new(), capacity: Some(capacity), repositories: vec![AnnouncedRepository { directory: String::new(), origin: ORIGIN.into() }], accepting: true, steer: None, form: None, not_accepting_reason: None, assistant_record: 0, capabilities: Vec::new(), teammates: None }
    }

    /// One of the person's own machines; `here` is this one.
    fn mine(name: &str, here: bool) -> Candidate {
        Candidate { announcement: announcement(name, "anthropic"), online: true, here, placed_recently: 0, teammate: None }
    }

    /// This machine, busy: every build slot in use.
    fn busy_here() -> Candidate {
        let mut c = mine("laptop", true);
        c.announcement.capacity.as_mut().unwrap().build_slots.in_use = 4;
        c
    }

    /// A teammate's shared machine in `ws`'s `clusters`, sharing `work-api`.
    fn theirs(name: &str, owner: &str, ws: &str, clusters: &[&str]) -> Candidate {
        let mut a = announcement(name, "work-api");
        a.teammates = Some(Teammates { owner: "aa".repeat(32), clusters: clusters.iter().map(|c| ClusterRef { workspace: ws.into(), cluster: (*c).into() }).collect(), shareable: vec!["work-api".into()], slots: Slots { in_use: 0, total: 2 }, spend: Vec::new(), people_list_at: NOW - DAY });
        Candidate { announcement: a, online: true, here: false, placed_recently: 0, teammate: Some(Teammate { owner: owner.into(), user: format!("user-{owner}"), root: [0xaa; 32], workspace: ws.into(), workspace_name: "Acme".into(), counted: false }) }
    }

    fn team() -> Team {
        Team { workspace: Some("acme".into()), clusters: vec![("acme".into(), "default".into()), ("acme".into(), "design".into())], now: NOW, ..Team::default() }
    }

    fn pick(c: &[Candidate], host: Option<&HostPin>, t: &Team) -> Result<Choice, String> {
        let m = model();
        choose_with(c, &Ask { origin: ORIGIN, clone_url: URL, model: &m, host }, t)
    }

    fn first(c: &[Candidate], choice: &Choice) -> String {
        match choice.picks[0] {
            Pick::Here => "here".into(),
            Pick::There(i) => c[i].announcement.name.clone(),
        }
    }

    #[test]
    fn cl05_placement_choose_takes_own_machines_first_and_teammates_only_when_own_are_busy() {
        // This machine has room: it runs here, teammates or not.
        let c = vec![mine("laptop", true), theirs("rig", "Maya", "acme", &["default"])];
        assert_eq!(first(&c, &pick(&c, None, &team()).unwrap()), "here");
        // Busy here, a free own machine: the own machine, never the teammate's.
        let c = vec![busy_here(), mine("desktop", false), theirs("rig", "Maya", "acme", &["default"])];
        let got = pick(&c, None, &team()).unwrap();
        assert_eq!(first(&c, &got), "desktop");
        assert!(!got.picks.contains(&Pick::There(2)), "no teammate while an own machine has room: {got:?}");
        // Busy here and every own machine ruled out: the teammate's, this machine last.
        let mut gone = mine("desktop", false);
        gone.online = false;
        let c = vec![busy_here(), gone, theirs("rig", "Maya", "acme", &["default"])];
        let got = pick(&c, None, &team()).unwrap();
        assert_eq!((first(&c, &got), got.picks.last(), got.why.as_str()), ("rig".into(), Some(&Pick::Here), lines::BUSY));
        // Without a workspace (the person joined none), no teammate is a candidate.
        let alone = pick(&c, None, &Team { workspace: None, ..team() }).unwrap();
        assert_eq!(alone.picks, vec![Pick::Here], "busy, but nothing else can take it: here, as today");
        // `any` and `any:<os>` are the person's own machines alone.
        assert_eq!(pick(&c, Some(&HostPin::Any), &team()).unwrap().picks, vec![Pick::Here]);
    }

    #[test]
    fn cl05_placement_choose_never_crosses_the_workspace_boundary_unpinned() {
        let c = vec![busy_here(), theirs("box", "Lee", "beta", &["default"])];
        assert_eq!(pick(&c, None, &team()).unwrap().picks, vec![Pick::Here], "beta's machine is not a candidate from acme's repository");
        // Pinned to beta's cluster by its qualified name, it is.
        let t = Team { clusters: vec![("acme".into(), "default".into()), ("beta".into(), "default".into())], ..team() };
        let got = pick(&c, Some(&HostPin::parse("cluster:beta/default").unwrap()), &t).unwrap();
        assert_eq!(first(&c, &got), "box");
        // An unqualified name in two of the person's workspaces is refused, naming both.
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"]), theirs("box", "Lee", "beta", &["default"])];
        let err = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &t).unwrap_err();
        assert_eq!(err, lines::ambiguous("default", &["acme", "beta"]));
        assert_eq!(err, "cluster:default is a cluster in more than one of your workspaces — say which: cluster:acme/default, cluster:beta/default");
    }

    #[test]
    fn cl05_placement_choose_narrows_teammates_to_the_configured_cluster_and_on_beats_it() {
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"]), theirs("studio", "Ana", "acme", &["default", "design"])];
        let design = Team { cluster: Some("design".into()), ..team() };
        let got = pick(&c, None, &design).unwrap();
        assert_eq!(got.picks, vec![Pick::There(2), Pick::Here], "only design's machine: {got:?}");
        // The person's own machines stay candidates whatever the config says.
        let c2 = vec![busy_here(), mine("desktop", false), theirs("studio", "Ana", "acme", &["design"])];
        assert_eq!(first(&c2, &pick(&c2, None, &design).unwrap()), "desktop");
        // --on beats the config: cluster:default reaches rig, which design's config would not.
        let mut full = theirs("studio", "Ana", "acme", &["default", "design"]);
        full.announcement.teammates.as_mut().unwrap().slots.in_use = 2;
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"]), full];
        let got = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &design).unwrap();
        assert_eq!((first(&c, &got), got.why.as_str()), ("rig".into(), "you asked for cluster:default"));
        // A cluster the person isn't in.
        assert_eq!(pick(&c, Some(&HostPin::parse("cluster:ops").unwrap()), &team()).unwrap_err(), "ops isn't a cluster you're in — yours: gruntas cluster");
    }

    #[test]
    fn cl05_placement_choose_skips_a_teammate_machine_with_each_reason() {
        let t = team();
        let base = || theirs("rig", "Maya", "acme", &["default"]);
        let mut cases: Vec<(Candidate, String)> = Vec::new();
        let mut no_account = base();
        no_account.announcement.teammates.as_mut().unwrap().shareable.clear();
        cases.push((no_account, lines::no_account("rig", "Maya", "default", Some("claude-sonnet-5-5"))));
        let mut full = base();
        full.announcement.teammates.as_mut().unwrap().slots.in_use = 2;
        cases.push((full, "rig has no room for teammates (2 of 2 in use) — it frees up when a task ends".into()));
        let mut off = base();
        off.announcement.accepting = false;
        off.announcement.not_accepting_reason = Some(NotAccepting::AcceptOff);
        cases.push((off, "rig isn't taking work now — Maya can turn it on: gruntas server accept on".into()));
        let mut battery = base();
        battery.announcement.accepting = false;
        battery.announcement.not_accepting_reason = Some(NotAccepting::OnBattery);
        cases.push((battery, "rig is on battery — it takes work again on mains power".into()));
        let mut unclone = base();
        unclone.announcement.repositories.clear();
        cases.push((unclone, "rig has no clone of github.com/acme/app — Maya can run: git clone https://github.com/acme/app.git".into()));
        let mut stale = base();
        stale.announcement.teammates.as_mut().unwrap().people_list_at = NOW - 8 * DAY;
        cases.push((stale, "rig hasn't heard from Acme's people list in 7 days — an admin of Acme can fix it by starting any of their machines".into()));
        let mut offline = base();
        offline.online = false;
        cases.push((offline, "rig is offline — it takes tasks again once Maya starts it".into()));
        // One with no offer (a gruntas older than clusters) is in no
        // cluster, so a cluster pin never reaches it; read alone, it says why.
        let mut old = base();
        old.announcement.teammates = None;
        let m = model();
        let ask = Ask { origin: ORIGIN, clone_url: URL, model: &m, host: None };
        assert_eq!(teammate_ruled_out(&old, &ask, &t, false).as_deref(), Some("rig runs a gruntas older than clusters — Maya can update it: gruntas upgrade"));
        assert_eq!(pick(&[busy_here(), old], None, &t).unwrap().picks, vec![Pick::Here]);
        assert_eq!(lines::no_account("rig", "Maya", "default", Some("claude-sonnet-5-5")), "rig has no account teammates can use for claude-sonnet-5-5 — Maya can add one: gruntas cluster join default --account <api-key account>");
        for (machine, why) in cases {
            // Unpinned, busy here: skipped, this machine runs it as today.
            let c = vec![busy_here(), machine.clone()];
            assert_eq!(pick(&c, None, &t).unwrap().picks, vec![Pick::Here], "{why}");
            // Pinned to the cluster with this machine busy: refused, with the reason.
            let err = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &t).unwrap_err();
            assert_eq!(err, format!("{}\n- {why}", lines::full_and_busy("default")));
        }
        // A teammate's machine serves the model on any of its shareable
        // instances, whatever the delegator's instance is called.
        let c = vec![busy_here(), base()];
        assert_eq!(first(&c, &pick(&c, None, &t).unwrap()), "rig");
    }

    #[test]
    fn cl05_placement_choose_skips_an_over_limit_machine_and_strict_refuses() {
        let limited = Team { limit: Some((2, 2)), ..team() };
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"])];
        let err = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &limited).unwrap_err();
        assert!(err.ends_with("- rig is over your 2-machine limit — skipped. More machines: gruntas billing"), "{err}");
        assert_eq!(pick(&c, None, &limited).unwrap().picks, vec![Pick::Here], "skipped, on to this machine");
        // One already counted toward the limit is no further machine, and is preferred.
        let mut counted = theirs("mini", "Maya", "acme", &["default"]);
        counted.teammate.as_mut().unwrap().counted = true;
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"]), counted];
        assert_eq!(first(&c, &pick(&c, None, &limited).unwrap()), "mini");
        let c2 = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"]), { let mut m = theirs("mini", "Maya", "acme", &["default"]); m.teammate.as_mut().unwrap().counted = true; m }];
        assert_eq!(first(&c2, &pick(&c2, None, &Team { limit: Some((5, 2)), ..team() }).unwrap()), "mini", "the counted one first even under the limit");
        // Only a machine named by --on goes to the registry's lease (402 sync_machine_limit).
        let c = vec![busy_here(), theirs("rig", "Maya", "acme", &["default"])];
        let got = pick(&c, Some(&HostPin::Machine("rig".into())), &limited).unwrap();
        assert_eq!((got.picks.clone(), got.why.as_str()), (vec![Pick::There(1)], "you asked for rig"));
        // A full cluster with room here falls back here and says so; --strict refuses.
        let c = vec![mine("laptop", true), theirs("rig", "Maya", "acme", &["default"])];
        let got = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &limited).unwrap();
        assert_eq!((got.picks.clone(), got.why.as_str()), (vec![Pick::Here], "default is full, so it runs on this machine"));
        let strict = Team { strict: true, ..limited.clone() };
        let err = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &strict).unwrap_err();
        assert!(err.starts_with("default is full, and --strict runs nothing on this machine instead — try again, or pin a machine: gruntas machines"), "{err}");
        // With room, --strict never falls back here.
        let got = pick(&c, Some(&HostPin::parse("cluster:default").unwrap()), &Team { strict: true, ..team() }).unwrap();
        assert_eq!(got.picks, vec![Pick::There(1)]);
    }

    /// The lines placement says, held as they are (R-CLU-19, R-CLU-20,
    /// R-CLU-23; the spec's Screens).
    #[test]
    fn cl05_golden_output_for_the_placement_line_the_30_day_notice_and_every_refusal() {
        assert_eq!(lines::placed("rig", Some(("Maya", "default")), lines::BUSY, false), "→ rig (Maya's, default) — your machines are busy");
        assert_eq!(lines::placed("rig", Some(("Maya", "default")), lines::BUSY, true), "→ rig (Maya's, default) with your uncommitted changes — your machines are busy");
        assert_eq!(lines::placed("desktop", None, "this machine is busy (4 of 4 build slots in use)", false), "→ desktop — this machine is busy (4 of 4 build slots in use)");
        assert_eq!(lines::follow("7f3a2c"), "follow: gruntas sessions attach 7f3a2c · gruntas status");
        assert_eq!(lines::detached("rig"), "still running on rig");
        assert_eq!(lines::counts("rig", Some(2), false).as_deref(), Some("rig now counts as one of your 2 machines for 30 days."));
        assert_eq!(lines::counts("rig", Some(2), true), None, "already counted");
        assert_eq!(lines::counts("rig", None, false), None, "a plan without a limit says nothing");
        assert_eq!(lines::subscription_only("desk"), "desk has only a subscription login, which is never shared — add an API key: gruntas connect");
        assert_eq!(lines::over_limit("rig", 2), "rig is over your 2-machine limit — skipped. More machines: gruntas billing");
        assert_eq!(lines::no_room("rig", 2, 2), "rig has no room for teammates (2 of 2 in use) — it frees up when a task ends");
        assert_eq!(lines::no_clone("rig", "Maya", "acme/app", "<url>"), "rig has no clone of acme/app — Maya can run: git clone <url>");
        assert_eq!(lines::not_yours("design"), "design isn't a cluster you're in — yours: gruntas cluster");
        assert_eq!(lines::full_and_busy("design"), "design is full and this machine is busy — try again, or pin a machine: gruntas machines");
        assert_eq!(lines::no_account("desk", "Maya", "default", None), "desk has no account teammates can use — Maya can add one: gruntas cluster join default --account <api-key account>");
        // The grammar: one pin grammar, and a bare cluster name is a machine name.
        assert_eq!(HostPin::parse("cluster:default"), Ok(HostPin::Cluster { workspace: None, name: "default".into() }));
        assert_eq!(HostPin::parse("cluster:acme/design"), Ok(HostPin::Cluster { workspace: Some("acme".into()), name: "design".into() }));
        assert_eq!(HostPin::parse("default"), Ok(HostPin::Machine("default".into())));
        assert_eq!(HostPin::parse("cluster:").unwrap_err(), "cluster: names no cluster: cluster:<name> or cluster:<workspace>/<name>, e.g. cluster:default — gruntas cluster lists yours");
        assert!(HostPin::parse("cluster:acme/").is_err() && HostPin::parse("cluster:/x").is_err());
        assert_eq!(HostPin::parse("cluster:acme/design").unwrap().written(), "cluster:acme/design");
    }

    // `cl05_gruntas_delegate_with_host_cluster_default_places_on_a_teammates_machine_on_the_stand_in`
    // is in `cl04`, whose stand-in world of two people it uses.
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
