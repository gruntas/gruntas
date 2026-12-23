//! The central state train's acceptance tests (central state spec), landed
//! pending by its contract ticket, CS01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies; editing another ticket's test is a deviation its PR names.
//!
//! The seam is the stand-in registry (gruntas-devregistry) driven through
//! `gruntas_api::sync`, daemons two at a time against one stand-in, and
//! the store's records and fold from `gruntas_client::store` (CS01), whose
//! shared vectors are `crates/gruntas-core/tests/fixtures/store_vectors.json`.

/// CS03 — Read session status from the store. Two daemons' publishers
/// (`status_store::Publisher`, as `boards::tick` runs it) against one
/// stand-in, read as `gruntas status` and `gruntas_status` read
/// (`status_store::read`, which both call).
pub(crate) mod cs03 {
    use gruntas_api::Client;
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::presence::{self, Announcement};
    use gruntas_client::status::{
        Board, Field, Health, Message, Task, TaskMetadata, TaskState, TaskStatus,
    };
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::announce::Announcer;
    use gruntas_harness::sync::status_store::{self, Publisher, Read, Reading, Source};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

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
                key: format!("krowk_sk_cs03#{name}"),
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
            let signing = SigningKey::from_secret(&self.signing.secret_bytes()[..]).unwrap();
            Client::new(url, &self.key)
                .signed_by(DeviceSigner::new(self.device.id(), signing).shared())
        }
    }

    /// One daemon: its announcer, its publisher and its sessions.
    pub(crate) struct Daemon {
        pub(crate) a: Announcer,
        pub(crate) publisher: Publisher,
        pub(crate) signing: SigningKey,
        name: &'static str,
    }

    /// The stand-in, and alpha and bravo on the person's list.
    pub(crate) struct Person {
        _registry: gruntas_devregistry::Running,
        pub(crate) alpha: Daemon,
        pub(crate) bravo: Daemon,
        pub(crate) cache: PathBuf,
    }

    pub(crate) fn person(test: &str) -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (alpha, bravo) = (Machine::new("alpha"), Machine::new("bravo"));
        let (chain, start) =
            Chain::start(alpha.subject("alpha"), &alpha.signing, None, T0).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
            b.iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect()
        };
        let init = ListPost {
            entries: entries(&start.entries),
            links: Vec::new(),
            wraps: vec![(
                alpha.device.id().to_string(),
                hex(&start.newest.wrap_to(&alpha.device.public()).unwrap()),
            )],
            start_over: false,
        };
        alpha.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain
            .batch(
                &start.newest,
                vec![Change::Add(bravo.subject("bravo"))],
                alpha.device.id(),
                &alpha.signing,
                T0 + 1,
            )
            .unwrap();
        let append = ListPost {
            entries: entries(&added.entries),
            links: Vec::new(),
            wraps: vec![(
                bravo.device.id().to_string(),
                hex(&added.newest.wrap_to(&bravo.device.public()).unwrap()),
            )],
            start_over: false,
        };
        alpha.client(&url).append_device_list(&append).unwrap();
        bravo.client(&url).claim_key_device().unwrap();
        let daemon = |m: &Machine, name: &'static str| Daemon {
            a: Announcer {
                api: Arc::new(m.client(&url)),
                keys: UserKeys::new(added.newest.clone(), []).unwrap(),
                chain: chain.clone(),
                device: m.device.id(),
            },
            publisher: Publisher::signed_by(&m.signing),
            signing: SigningKey::from_secret(&m.signing.secret_bytes()[..]).unwrap(),
            name,
        };
        let cache =
            std::env::temp_dir().join(format!("gruntas-cs03-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).unwrap();
        Person {
            alpha: daemon(&alpha, "alpha"),
            bravo: daemon(&bravo, "bravo"),
            _registry: registry,
            cache,
        }
    }

    impl Drop for Person {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.cache);
        }
    }

    pub(crate) fn task(id: &str, state: TaskState) -> Task {
        let now = jiff::Timestamp::now().to_string();
        let mut t = Task {
            id: id.into(),
            status: TaskStatus {
                state,
                message: Some(Message::text(format!("{id}-m"), format!("{id} at work"))),
                timestamp: now.clone(),
            },
            history: Vec::new(),
            metadata: TaskMetadata::default(),
        };
        let g = &mut t.metadata.gruntas;
        g.health = Some(Field::harness(Health::Serving));
        g.project = Some(Field::harness("github.com/acme/app".into()));
        g.last_activity = Some(Field::harness(now));
        t
    }

    impl Daemon {
        pub(crate) fn board(&self, tasks: Vec<Task>) -> Board {
            Board {
                device: self.a.device.to_string(),
                published_at: jiff::Timestamp::now().to_string(),
                sessions: tasks.iter().map(|t| t.id.clone()).collect(),
                tasks,
                load_history: Vec::new(),
            }
        }

        /// Its presence, naming the `state` capability or not.
        pub(crate) fn announce(&self, capable: bool) {
            let a = Announcement {
                device: self.a.device.to_string(),
                name: self.name.into(),
                os: "linux".into(),
                version: "dev".into(),
                online_since_ms: 0,
                instances: Vec::new(),
                directories: Vec::new(),
                sessions: Vec::new(),
                capacity: None,
                repositories: Vec::new(),
                accepting: false,
                not_accepting_reason: None,
                steer: None,
                form: None,
                assistant_record: 0,
                capabilities: if capable {
                    vec![presence::STATE.into()]
                } else {
                    Vec::new()
                },
                teammates: None,
                auto_upgrade: None,
                ..Default::default()
            };
            let sealed =
                presence::seal(&a, &self.a.keys, self.a.chain.generation(), &self.a.device)
                    .unwrap();
            self.a.api.put_presence(&sealed, 30).unwrap();
        }

        /// One tick of its publisher with `tasks` on its board, a presence
        /// refresh with it.
        fn publish(&mut self, tasks: Vec<Task>) {
            self.announce(true);
            self.publisher.refreshed();
            let b = self.board(tasks);
            self.publisher.publish(&b, &self.a, Instant::now()).unwrap();
        }

        /// Every machine as this one reads them, from the feed `source`
        /// gives (the registry, unless a test's).
        pub(crate) fn read_from(
            &self,
            cache: &std::path::Path,
            source: Option<&dyn Source>,
        ) -> Reading {
            let r = status_store::Reader {
                api: &self.a.api,
                keys: &self.a.keys,
                chain: &self.a.chain,
                cache: Some(&cache.join(format!("{}-{}", self.name, status_store::CACHE_FILE))),
            };
            match source {
                Some(s) => status_store::read_from(&r, s).unwrap(),
                None => status_store::read(&r).unwrap(),
            }
        }
    }

    pub(crate) fn machine<'a>(reading: &'a Reading, d: &Daemon) -> &'a Read {
        reading
            .machines
            .iter()
            .find(|m| m.device == d.a.device.to_string())
            .unwrap_or_else(|| panic!("{} is not read: {reading:?}", d.name))
    }

    fn states(r: &Read) -> Vec<(String, TaskState)> {
        r.board
            .as_ref()
            .unwrap()
            .tasks
            .iter()
            .map(|t| (t.id.clone(), t.status.state))
            .collect()
    }

    #[test]
    fn cs03_gruntas_status_on_either_of_two_daemons_shows_both_machines_sessions_without_a_host_command_or_board_fetch()
     {
        let mut p = person("both");
        p.alpha.publish(vec![
            task("a-1", TaskState::Working),
            task("a-2", TaskState::InputRequired),
        ]);
        p.bravo.publish(vec![task("b-1", TaskState::Working)]);
        // Neither machine published a board, and nothing was asked of
        // either: what shows came from the store.
        for reader in [&p.alpha, &p.bravo] {
            let reading = reader.read_from(&p.cache, None);
            assert!(reading.notes.is_empty(), "{reading:?}");
            let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
            assert_eq!(
                states(a),
                [
                    ("a-1".to_string(), TaskState::Working),
                    ("a-2".to_string(), TaskState::InputRequired)
                ]
            );
            assert_eq!(states(b), [("b-1".to_string(), TaskState::Working)]);
            for m in [a, b] {
                assert!(
                    m.live.as_ref().is_some_and(|l| l.fresh)
                        && !m.needs_update
                        && m.reports.is_empty(),
                    "{m:?}"
                );
            }
        }
        // Read again from the cache's cursor: the same, and nothing new.
        let again = p.bravo.read_from(&p.cache, None);
        assert_eq!(states(machine(&again, &p.alpha)).len(), 2);
        assert!(
            p.alpha
                .a
                .api
                .status_board(&p.alpha.a.device.to_string())
                .unwrap()
                .is_none(),
            "no board was published or fetched"
        );
    }

    #[test]
    fn cs03_a_status_change_reaches_the_other_machines_reader_within_5_s_plus_one_feed_round() {
        let mut p = person("change");
        p.alpha.publish(vec![task("a-1", TaskState::Working)]);
        assert_eq!(
            states(machine(&p.bravo.read_from(&p.cache, None), &p.alpha)),
            [("a-1".to_string(), TaskState::Working)]
        );
        // The session asks for input just after its last publish: within
        // the session's 5 s coalescing, so it goes once that passes.
        let changed = Instant::now();
        let board = p.alpha.board(vec![task("a-1", TaskState::InputRequired)]);
        let (mut publisher, a) = (
            std::mem::replace(&mut p.alpha.publisher, Publisher::new(None)),
            Announcer {
                api: p.alpha.a.api.clone(),
                keys: UserKeys::new(p.alpha.a.keys.newest().clone(), []).unwrap(),
                chain: p.alpha.a.chain.clone(),
                device: p.alpha.a.device,
            },
        );
        let ticking = std::thread::spawn(move || {
            // The daemon's tick, every `boards::POLL`.
            while changed.elapsed() < Duration::from_secs(9) {
                publisher.tick(&board, &a, Instant::now());
                std::thread::sleep(gruntas_harness::sync::boards::POLL);
            }
        });
        let seen = loop {
            let reading = p.bravo.read_from(&p.cache, None);
            if states(machine(&reading, &p.alpha))
                == [("a-1".to_string(), TaskState::InputRequired)]
            {
                break changed.elapsed();
            }
            assert!(
                changed.elapsed() < Duration::from_secs(9),
                "the change never reached bravo: {reading:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        };
        // 5 s of coalescing, one poll of the daemon, one feed round.
        assert!(
            seen <= Duration::from_secs(5)
                + gruntas_harness::sync::boards::POLL
                + Duration::from_secs(1),
            "seen after {seen:?}"
        );
        ticking.join().unwrap();
    }

    #[test]
    fn cs03_a_stopped_daemons_sessions_show_last_known_age_health_unknown_never_working() {
        let mut p = person("stopped");
        p.alpha.publish(vec![
            task("a-1", TaskState::Working),
            task("a-2", TaskState::InputRequired),
        ]);
        assert!(
            machine(&p.bravo.read_from(&p.cache, None), &p.alpha)
                .live
                .as_ref()
                .is_some_and(|l| l.fresh)
        );
        // Stopped: its presence withdrawn (`host stop`), its records left.
        p.alpha.a.api.delete_presence().unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let a = machine(&reading, &p.alpha);
        let live = a.live.as_ref().unwrap();
        assert!(
            !live.fresh && live.head_received_at.is_some(),
            "last known, from its head: {a:?}"
        );
        let tasks = &a.board.as_ref().unwrap().tasks;
        assert_eq!(tasks.len(), 2);
        for t in tasks {
            assert_ne!(t.status.state, TaskState::Working, "never working: {t:?}");
            assert_eq!(
                t.metadata.gruntas.health.as_ref().map(|h| h.value),
                Some(Health::Unknown)
            );
        }
        assert_eq!(
            tasks[1].status.state,
            TaskState::InputRequired,
            "a state other than working is its last known"
        );
    }

    /// The stand-in, misbehaving: every feed it answers leaves out one of
    /// alpha's session records.
    struct Withholding<'a> {
        api: &'a Client,
        device: String,
    }

    impl Source for Withholding<'_> {
        fn feed(&self, since: u64) -> Result<gruntas_api::state::Feed, gruntas_api::Error> {
            let mut feed = self.api.state_feed(since, Duration::ZERO)?;
            if let Some(i) = feed.records.iter().position(|r| {
                r.kind == gruntas_api::state::Kind::Session
                    && r.device.eq_ignore_ascii_case(&self.device)
            }) {
                feed.records.remove(i);
            }
            Ok(feed)
        }
    }

    #[test]
    fn cs03_a_record_a_misbehaving_stand_in_withholds_is_caught_by_the_head_and_reported() {
        let mut p = person("withheld");
        p.alpha.publish(vec![
            task("a-1", TaskState::Working),
            task("a-2", TaskState::Working),
        ]);
        p.bravo.announce(true);
        let hostile = Withholding {
            api: &p.bravo.a.api,
            device: p.alpha.a.device.to_string(),
        };
        let reading = p.bravo.read_from(&p.cache, Some(&hostile));
        let a = machine(&reading, &p.alpha);
        assert_eq!(states(a).len(), 1, "one served, one withheld: {a:?}");
        assert!(
            a.reports
                .iter()
                .any(|r| r.contains("withheld 1 of its records that its head names")),
            "{:?}",
            a.reports
        );
        // An honest read, from the same cache, has both and nothing to say.
        let honest = p.bravo.read_from(&p.cache, None);
        let a = machine(&honest, &p.alpha);
        assert!(a.reports.is_empty() && states(a).len() == 2, "{a:?}");
    }

    #[test]
    fn cs03_an_older_daemon_still_shows_through_its_board_marked_as_needing_an_update() {
        let mut p = person("older");
        p.alpha.publish(vec![task("a-1", TaskState::Working)]);
        // bravo is older: a presence with no capability, and a board.
        p.bravo.announce(false);
        let board = p.bravo.board(vec![task("b-1", TaskState::Working)]);
        gruntas_harness::sync::boards::publish(
            &board,
            &p.bravo.a,
            &gruntas_client::status::statistics_id(),
        )
        .unwrap();
        let reading = p.alpha.read_from(&p.cache, None);
        let b = machine(&reading, &p.bravo);
        assert!(b.live.is_none() && b.needs_update && b.online, "{b:?}");
        assert_eq!(states(b), [("b-1".to_string(), TaskState::Working)]);
        let a = machine(&reading, &p.alpha);
        assert!(a.live.is_some() && !a.needs_update, "{a:?}");
    }

    /// Review round 1 (D3): a session taken to another machine keeps its
    /// record, now written by its new host only; the old host, still
    /// listing it, stops writing it, and its head naming the session is
    /// not read as the registry withholding it.
    #[test]
    fn cs03_a_session_taken_to_another_machine_is_written_by_its_new_host_only() {
        let mut p = person("taken");
        p.alpha.publish(vec![task("moving", TaskState::Working)]);
        // The take ends it on alpha (its Task over as of the take), before
        // bravo writes.
        let mut stale = task("moving", TaskState::Completed);
        stale.metadata.gruntas.health = Some(Field::harness(Health::NotServing));
        std::thread::sleep(Duration::from_millis(5));
        p.bravo
            .publish(vec![task("moving", TaskState::InputRequired)]);
        let reading = p.bravo.read_from(&p.cache, None);
        let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
        assert_eq!(
            states(b),
            [("moving".to_string(), TaskState::InputRequired)]
        );
        assert!(
            states(a).is_empty() && a.reports.is_empty(),
            "moved, not withheld: {a:?}"
        );
        // alpha's board still lists it, changed, past its coalescing: its
        // write conflicts, and from then on it leaves the session alone.
        let later = Instant::now() + Duration::from_secs(6);
        let board = p.alpha.board(vec![stale]);
        let first = p.alpha.publisher.publish(&board, &p.alpha.a, later);
        assert_eq!(
            first.as_ref().map_err(|(code, _)| code.as_str()),
            Err(gruntas_api::state::CONFLICT),
            "{first:?}"
        );
        p.alpha
            .publisher
            .publish(&board, &p.alpha.a, later + Duration::from_secs(6))
            .unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
        assert_eq!(
            states(b),
            [("moving".to_string(), TaskState::InputRequired)],
            "bravo's word stands"
        );
        assert!(
            states(a).is_empty() && a.reports.is_empty() && b.reports.is_empty(),
            "{a:?} {b:?}"
        );
        // alpha restarts, its board unchanged: it reads who wrote the
        // record from its signature, and leaves it to bravo.
        p.alpha.publisher = Publisher::signed_by(&p.alpha.signing);
        p.alpha
            .publisher
            .publish(&board, &p.alpha.a, Instant::now())
            .unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        assert_eq!(
            states(machine(&reading, &p.bravo)),
            [("moving".to_string(), TaskState::InputRequired)],
            "after a restart too"
        );
        assert!(
            machine(&reading, &p.alpha).reports.is_empty(),
            "{reading:?}"
        );
        // bravo restarts after the session finished there, before any of
        // its writes landed again: its Task changed after alpha's record,
        // so it writes the final state.
        let done = p.bravo.board(vec![task("moving", TaskState::Completed)]);
        p.bravo.publisher = Publisher::signed_by(&p.bravo.signing);
        p.bravo
            .publisher
            .publish(&done, &p.bravo.a, Instant::now())
            .unwrap();
        let reading = p.alpha.read_from(&p.cache, None);
        assert_eq!(
            states(machine(&reading, &p.bravo)),
            [("moving".to_string(), TaskState::Completed)]
        );
    }
}

/// CS04 — Keep one list across machines.
///
/// Three machines of one person against one stand-in, each with its own
/// daemon directory (`lists.json`) and its own handle on the store
/// (`sync::shared_lists::Shared`), making changes as their daemons do
/// (`daemon::lists::take`). A machine's head (D8) is written as its daemon
/// publishes it, naming the session records it writes.
mod cs04 {
    use gruntas_api::Client;
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::host_command::ListsQuery;
    use gruntas_client::lists::{ListState, ListTaskState, NewTask, Refusal};
    use gruntas_client::protocol::{Activity, Registration};
    use gruntas_client::store::head::{Head, HeadEntry, seal_head};
    use gruntas_client::store::{Kind, Writer};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::daemon::lists::{Asker, Caller, Store, asker, take};
    use gruntas_harness::daemon::registry::Registry;
    use gruntas_harness::daemon::tasks::Tasks;
    use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
    use std::collections::HashSet;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Barrier};

    const TOKEN: &str = "krowk_sk_cs04";
    const T0: u64 = 1_790_000_000;
    pub(super) const PROJECT: &str = "github.com/Acme/App";
    pub(super) const KEY: &str = "integration/central-state";

    pub(super) struct Machine {
        pub(super) device: DeviceKey,
        signing: [u8; 32],
        key: String,
        pub(super) dir: PathBuf,
        /// Its head's version, as its daemon keeps it.
        head: AtomicU64,
        head_bytes: std::sync::Mutex<Option<Vec<u8>>>,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            let dir = std::env::temp_dir().join(format!(
                "gruntas-cs04-{name}-{}-{}",
                std::process::id(),
                gruntas_store::new_id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Machine {
                device: DeviceKey::generate(),
                signing: *SigningKey::generate().secret_bytes(),
                key: format!("{TOKEN}#{name}"),
                dir,
                head: AtomicU64::new(0),
                head_bytes: std::sync::Mutex::new(None),
            }
        }

        pub(super) fn signing(&self) -> SigningKey {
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

        pub(super) fn client(&self, url: &str) -> Client {
            Client::new(url, &self.key)
                .signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
        }
    }

    /// The stand-in, and the person's three machines: the desk that started
    /// the device list, the laptop and a third it added.
    pub(super) struct Person {
        pub(super) _registry: gruntas_devregistry::Running,
        pub(super) url: String,
        pub(super) desk: Machine,
        pub(super) laptop: Machine,
        pub(super) third: Machine,
        pub(super) chain: Chain,
        pub(super) user: UserKey,
    }

    pub(super) fn person() -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop, third) = (
            Machine::new("desk"),
            Machine::new("laptop"),
            Machine::new("third"),
        );
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing(), None, T0).unwrap();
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
                desk.device.id().to_string(),
                hex(&user.wrap_to(&desk.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain
            .batch(
                &user,
                vec![
                    Change::Add(laptop.subject("laptop")),
                    Change::Add(third.subject("third")),
                ],
                desk.device.id(),
                &desk.signing(),
                T0 + 1,
            )
            .unwrap();
        let wraps = [&laptop, &third]
            .iter()
            .map(|m| {
                (
                    m.device.id().to_string(),
                    hex(&user.wrap_to(&m.device.public()).unwrap()),
                )
            })
            .collect();
        desk.client(&url)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps,
                start_over: false,
            })
            .unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        third.client(&url).claim_key_device().unwrap();
        Person {
            _registry: registry,
            url,
            desk,
            laptop,
            third,
            chain,
            user: added.newest,
        }
    }

    impl Person {
        /// `m`'s handle on the store, as its daemon connects it.
        pub(super) fn shared(&self, m: &Machine) -> Shared {
            Shared::connect(Keys {
                api: Arc::new(m.client(&self.url)),
                device: m.device.id(),
                signing: m.signing(),
                keys: UserKeys::new(self.user.clone(), []).unwrap(),
                chain: self.chain.clone(),
            })
            .unwrap()
        }

        /// `m`'s daemon publishes its head at `at`, naming the session
        /// records of `sessions` (D8).
        pub(super) fn head(
            &self,
            m: &Machine,
            shared: &Shared,
            sessions: &[&str],
            at: jiff::Timestamp,
        ) {
            let keys = UserKeys::new(self.user.clone(), []).unwrap();
            let signing = m.signing();
            let writer = Writer {
                device: m.device.id(),
                signing: &signing,
                keys: &keys,
                current_generation: self.chain.generation(),
            };
            let records = sessions
                .iter()
                .map(|s| HeadEntry {
                    id: shared.ids().session(s).to_string(),
                    kind: Kind::Session,
                    version: 1,
                })
                .collect();
            let head = Head {
                device: m.device.id().to_string(),
                published_at: at.to_string(),
                records,
            };
            let replaces = m.head.load(Ordering::SeqCst);
            let mut bytes = m.head_bytes.lock().unwrap();
            let (id, sealed) =
                seal_head(&head, replaces + 1, bytes.as_deref(), shared.ids(), &writer).unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &id.to_string(),
                    kind: WireKind::Head,
                    version: replaces + 1,
                    replaces,
                    hint: Hint::None,
                    sealed: &sealed.bytes,
                })
                .unwrap();
            m.head.store(replaces + 1, Ordering::SeqCst);
            *bytes = Some(sealed.bytes);
        }

        /// The list `key`'s record as the third machine reads it: its
        /// version and holder, and its tasks' ids.
        pub(super) fn read(&self, key: &str) -> Option<(u64, String, Vec<String>)> {
            self.shared(&self.third)
                .list(PROJECT, key)
                .unwrap()
                .map(|h| {
                    (
                        h.version,
                        h.record.list.holder.session,
                        h.record.list.tasks.iter().map(|t| t.id.clone()).collect(),
                    )
                })
        }
    }

    pub(super) fn session(n: u8) -> String {
        format!("0190f3c2-0000-7000-8000-0000000000{n:02x}")
    }

    pub(super) fn task(id: &str) -> NewTask {
        NewTask {
            id: id.into(),
            title: format!("task {id}"),
            ..NewTask::default()
        }
    }

    pub(super) fn list(session: &str, key: &str, tasks: Vec<NewTask>) -> Activity {
        Activity::List {
            session_id: session.into(),
            key: key.into(),
            title: format!("{key}, by {session}"),
            reference: None,
            tasks,
            state: None,
            pr: None,
        }
    }

    /// A session of `project` on a machine whose daemon has `here`.
    pub(super) fn who(session: &str, here: &[&str]) -> Asker {
        Asker {
            caller: Caller {
                session: session.into(),
                ..Caller::default()
            },
            project: PROJECT.into(),
            adopts: None,
            here: here.iter().map(|s| s.to_string()).collect::<HashSet<_>>(),
            hosted: here.iter().map(|s| s.to_string()).collect(),
        }
    }

    pub(super) fn now() -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    /// Longer ago than the presence lapse and a clock's allowed skew.
    fn stale() -> jiff::Timestamp {
        now()
            - jiff::SignedDuration::from_secs(
                shared_lists::LAPSE.as_secs() as i64
                    + gruntas_client::store::fold::CLOCK_SKEW_SECONDS
                    + 1,
            )
    }

    /// R-CST-8, D5: a repository checked out over ssh on one machine and
    /// https on another is one project, so its key names one list record.
    #[test]
    fn cs04_one_repository_over_ssh_on_one_machine_and_https_on_another_names_one_list() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let registered = |m: &Machine, s: &str, remote: &str| {
            let r: Registration = serde_json::from_value(
                serde_json::json!({ "sessionId": s, "harness": "claude", "repository": remote }),
            )
            .unwrap();
            let mut registry = Registry::load(&m.dir);
            registry.apply(&Activity::Register(r));
            registry
        };
        let (a, b) = (session(1), session(2));
        let ssh = registered(&p.desk, &a, "git@github.com:Acme/App.git");
        let https = registered(
            &p.laptop,
            &b,
            "https://someone:secret@GitHub.com:443/Acme/App",
        );
        let (ld, ll) = (
            list(&a, KEY, vec![task("a")]),
            list(&b, KEY, vec![task("b")]),
        );
        take(
            &p.desk.dir,
            &ld,
            &asker(&ld, &ssh, &Tasks::default(), None).unwrap(),
            Some(&desk),
            now(),
        )
        .unwrap();
        // The desk's head no longer names its session: the laptop's session
        // takes the list up, never makes a second one.
        p.head(&p.desk, &desk, &[], now());
        let (l, _) = take(
            &p.laptop.dir,
            &ll,
            &asker(&ll, &https, &Tasks::default(), None).unwrap(),
            Some(&laptop),
            now(),
        )
        .unwrap();
        // Canonical (projects D5): github.com folds the path's case.
        assert_eq!(l.project, PROJECT.to_lowercase());
        let all = p.shared(&p.third).lists(None).unwrap();
        assert_eq!(all.len(), 1, "one list record: {all:?}");
        let read = p
            .shared(&p.third)
            .list(&PROJECT.to_lowercase(), KEY)
            .unwrap()
            .map(|h| {
                (
                    h.version,
                    h.record.list.holder.session,
                    h.record
                        .list
                        .tasks
                        .iter()
                        .map(|t| t.id.clone())
                        .collect::<Vec<_>>(),
                )
            });
        assert_eq!(read, Some((2, b.clone(), vec!["a".into(), "b".into()])));
        assert_eq!(
            all[0].id,
            desk.ids()
                .list(&desk.ids().canonical_project(&PROJECT.to_lowercase()), KEY)
        );
        assert_eq!(
            desk.ids().project("git@github.com:Acme/App.git"),
            laptop.ids().project("https://GitHub.com/Acme/App")
        );
    }

    /// R-CST-9, D4: two machines creating one key at once race on version
    /// 0; the loser reads the winner's list and joins it, so one list holds
    /// both creates' tasks, merged by id, the winner holding it.
    #[test]
    fn cs04_two_machines_creating_one_key_at_once_leave_one_list_with_both_sets_of_tasks_merged_by_id()
     {
        let p = person();
        let (a, b) = (session(1), session(2));
        let barrier = Arc::new(Barrier::new(2));
        let racing = |m: &Machine| {
            let mut s = p.shared(m);
            let (barrier, first) = (barrier.clone(), Arc::new(AtomicBool::new(true)));
            // Both read the store empty before either writes.
            s.pause = Some(Arc::new(move || {
                if first.swap(false, Ordering::SeqCst) {
                    barrier.wait();
                }
            }));
            s
        };
        let (desk, laptop) = (racing(&p.desk), racing(&p.laptop));
        // Each holder is live where it runs: a fresh head names it.
        p.head(&p.desk, &desk, &[&a], now());
        p.head(&p.laptop, &laptop, &[&b], now());
        let (done_a, done_b) = std::thread::scope(|s| {
            let ta = s.spawn(|| {
                take(
                    &p.desk.dir,
                    &list(&a, KEY, vec![task("a"), task("shared")]),
                    &who(&a, &[&a]),
                    Some(&desk),
                    now(),
                )
            });
            let tb = s.spawn(|| {
                take(
                    &p.laptop.dir,
                    &list(&b, KEY, vec![task("b"), task("shared")]),
                    &who(&b, &[&b]),
                    Some(&laptop),
                    now(),
                )
            });
            (ta.join().unwrap(), tb.join().unwrap())
        });
        let (la, lb) = (done_a.unwrap().0, done_b.unwrap().0);
        assert_eq!(
            la.holder.session, lb.holder.session,
            "both answer the one list"
        );
        let winner = la.holder.session.clone();
        let (version, holder, mut tasks) = p.read(KEY).unwrap();
        tasks.sort();
        assert_eq!(
            (version, holder, tasks),
            (
                2,
                winner.clone(),
                vec!["a".to_string(), "b".into(), "shared".into()]
            )
        );
        assert_eq!(p.shared(&p.third).lists(None).unwrap().len(), 1);
        // The winner's title stays.
        assert_eq!(la.title, format!("{KEY}, by {winner}"));
    }

    /// R-CST-10, D16: a handoff keeps the session id, so the take writes
    /// nothing; the daemon now hosting the holder writes the list as the
    /// holder's, and a stranger can't claim it while its head is fresh.
    #[test]
    fn cs04_a_session_taken_to_another_machine_keeps_its_list_and_the_take_writes_no_list_version()
    {
        let p = person();
        let (desk, laptop, third) = (p.shared(&p.desk), p.shared(&p.laptop), p.shared(&p.third));
        let s = session(1);
        p.head(&p.desk, &desk, &[&s], now());
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a"), task("b")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));

        // The session moves: the desk lets it go, the laptop hosts it.
        p.head(&p.desk, &desk, &[], now());
        p.head(&p.laptop, &laptop, &[&s], now());
        assert_eq!(
            p.read(KEY).map(|r| r.0),
            Some(1),
            "the take wrote no list version"
        );

        let task_update = Activity::ListTask {
            session_id: s.clone(),
            key: KEY.into(),
            task: "a".into(),
            state: Some(ListTaskState::Done),
            pr: None,
            note: None,
            evidence: None,
        };
        let (l, _) = take(
            &p.laptop.dir,
            &task_update,
            &who(&s, &[&s]),
            Some(&laptop),
            now(),
        )
        .unwrap();
        assert_eq!(l.holder.session, s, "it still holds its list");
        assert_eq!(p.read(KEY).map(|r| (r.0, r.1)), Some((2, s.clone())));
        // Live on the laptop, wherever the reader is.
        let stranger = session(9);
        let e = take(
            &p.third.dir,
            &list(&stranger, KEY, vec![]),
            &who(&stranger, &[&stranger]),
            Some(&third),
            now(),
        )
        .unwrap_err();
        assert_eq!(e, Refusal::LiveHolder { holder: s.clone() });
        assert_eq!(p.read(KEY).map(|r| r.0), Some(2));
    }

    /// D16: a new session after a rollover, continuing the holder, calls
    /// gruntas_list with the key and takes the list over with one write,
    /// even while the old one is still live.
    #[test]
    fn cs04_a_new_session_after_a_rollover_takes_the_list_over_in_one_write() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (old, new) = (session(1), session(2));
        p.head(&p.desk, &desk, &[&old], now());
        take(
            &p.desk.dir,
            &list(&old, KEY, vec![task("a")]),
            &who(&old, &[&old]),
            Some(&desk),
            now(),
        )
        .unwrap();
        take(
            &p.desk.dir,
            &list(&old, KEY, vec![task("b")]),
            &who(&old, &[&old]),
            Some(&desk),
            now(),
        )
        .unwrap();
        assert_eq!(p.read(KEY).map(|r| r.0), Some(2));

        let rolled = Asker {
            caller: Caller {
                session: new.clone(),
                started_by: None,
                continues: Some(old.clone()),
            },
            project: PROJECT.into(),
            adopts: None,
            here: HashSet::from([new.clone()]),
            hosted: HashSet::from([new.clone()]),
        };
        let (l, _) = take(
            &p.laptop.dir,
            &list(&new, KEY, vec![task("c")]),
            &rolled,
            Some(&laptop),
            now(),
        )
        .unwrap();
        assert_eq!(l.holder.session, new);
        assert_eq!(
            p.read(KEY),
            Some((3, new.clone(), vec!["a".into(), "b".into(), "c".into()])),
            "one write took it over"
        );
    }

    /// D8, D16: a holder whose machine's head went stale (published longer
    /// ago than the presence lapse) may be claimed; one a fresh head names
    /// may not.
    #[test]
    fn cs04_a_holder_whose_heads_went_stale_can_be_claimed_and_one_with_a_fresh_head_cannot() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (holder, stranger) = (session(1), session(2));
        p.head(&p.desk, &desk, &[&holder], now());
        take(
            &p.desk.dir,
            &list(&holder, KEY, vec![task("a")]),
            &who(&holder, &[&holder]),
            Some(&desk),
            now(),
        )
        .unwrap();

        let claim = || {
            take(
                &p.laptop.dir,
                &list(&stranger, KEY, vec![task("b")]),
                &who(&stranger, &[&stranger]),
                Some(&laptop),
                now(),
            )
        };
        assert_eq!(
            claim().unwrap_err(),
            Refusal::LiveHolder {
                holder: holder.clone()
            }
        );
        assert_eq!(
            p.read(KEY).map(|r| r.0),
            Some(1),
            "a refused claim writes nothing"
        );

        // The desk's last head is older than the lapse: its holder is gone.
        // (Signed long ago: the stand-in stored it just now.)
        p.head(&p.desk, &desk, &[&holder], stale());
        let (l, _) = claim().unwrap();
        assert_eq!(l.holder.session, stranger);
        assert_eq!(
            p.read(KEY),
            Some((2, stranger.clone(), vec!["a".into(), "b".into()]))
        );
    }

    /// D16, until heads are published: with no head in the store, a holder
    /// of a list another machine wrote last is live there, so a stranger
    /// here can't claim it.
    #[test]
    fn cs04_without_any_head_a_list_another_machine_wrote_is_not_claimed() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (holder, stranger) = (session(1), session(2));
        take(
            &p.desk.dir,
            &list(&holder, KEY, vec![task("a")]),
            &who(&holder, &[&holder]),
            Some(&desk),
            now(),
        )
        .unwrap();
        let e = take(
            &p.laptop.dir,
            &list(&stranger, KEY, vec![task("b")]),
            &who(&stranger, &[&stranger]),
            Some(&laptop),
            now(),
        )
        .unwrap_err();
        assert_eq!(
            e,
            Refusal::LiveHolder {
                holder: holder.clone()
            }
        );
        assert!(
            Store::read(&p.laptop.dir, now())
                .unwrap()
                .list(PROJECT, KEY)
                .is_none_or(|l| l.tasks.len() == 1),
            "the refused claim kept nothing"
        );
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));
    }

    /// PJ02 (projects D6): a local project's list, and a decision asked on
    /// it, never reach the store, though the machine has one installed:
    /// every write through `shared_lists::update` keeps it here.
    #[test]
    fn pj02_a_local_projects_list_and_its_decision_never_reach_the_store() {
        let p = person();
        let (desk, third) = (p.shared(&p.desk), p.shared(&p.third));
        let s = session(1);
        p.head(&p.desk, &desk, &[&s], now());
        let local = "local:0123456789abcdef";
        let who = Asker {
            caller: Caller {
                session: s.clone(),
                ..Caller::default()
            },
            project: local.into(),
            adopts: None,
            here: HashSet::from([s.clone()]),
            hosted: HashSet::from([s.clone()]),
        };
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who,
            Some(&desk),
            now(),
        )
        .unwrap();
        let ask = gruntas_client::lists::LocalCall::Ask { session: s.clone(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap()) };
        shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(local), |st, _| {
            gruntas_harness::daemon::lists::local(
                st,
                &ask,
                &who.caller,
                Some(local),
                now(),
                gruntas_store::new_id,
            )
        })
        .unwrap()
        .unwrap();
        let kept = Store::read(&p.desk.dir, now()).unwrap();
        assert!(
            kept.list(local, KEY).is_some() && kept.decisions().iter().any(|d| d.project == local),
            "kept on this machine"
        );
        assert!(
            third.lists(None).unwrap().is_empty(),
            "nothing in the store"
        );
        let outbox =
            std::fs::read_to_string(p.desk.dir.join("list-outbox.json")).unwrap_or_default();
        assert!(
            !outbox.contains(local),
            "nothing waits to be sent: {outbox}"
        );
    }

    /// R-CST-17: gruntas_lists on a third machine reads the list from the
    /// store alone — no machine is asked anything — with its tasks, its
    /// open decision and its holder live.
    #[test]
    fn cs04_gruntas_lists_from_a_third_machine_shows_the_list_with_no_lists_command_sent() {
        let p = person();
        let (desk, third) = (p.shared(&p.desk), p.shared(&p.third));
        let s = session(1);
        p.head(&p.desk, &desk, &[&s], now());
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a"), task("b")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        let ask = gruntas_client::lists::LocalCall::Ask { session: s.clone(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap()) };
        let caller = Caller {
            session: s.clone(),
            ..Caller::default()
        };
        shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| {
            gruntas_harness::daemon::lists::local(
                st,
                &ask,
                &caller,
                Some(PROJECT),
                now(),
                gruntas_store::new_id,
            )
        })
        .unwrap()
        .unwrap();

        // Nothing of the desk's daemon or its files is reachable from here:
        // only the store.
        let page = shared_lists::page(
            &third,
            &ListsQuery {
                project: None,
                key: Some(KEY.into()),
                page: None,
                also: Vec::new(),
            },
            now(),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(page.lists.len(), 1);
        assert_eq!(
            (
                page.lists[0].key.as_str(),
                page.lists[0].holder.session.as_str()
            ),
            (KEY, s.as_str())
        );
        assert_eq!(
            page.lists[0].holder.health,
            Some(gruntas_client::status::Health::Serving)
        );
        assert_eq!(
            page.tasks
                .as_ref()
                .map(|t| t.tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>()),
            Some(vec!["a".to_string(), "b".into()])
        );
        assert_eq!(
            page.decisions
                .iter()
                .map(|d| d.question.as_str())
                .collect::<Vec<_>>(),
            ["Which first?"]
        );
        assert!(
            !p.third.dir.join("lists.json").exists(),
            "the third machine read no lists.json of its own"
        );
    }

    /// R-CST-4: a write that would seal a list over 256 KiB is refused
    /// naming the cap, and keeps nothing.
    #[test]
    fn cs04_a_list_that_would_seal_over_the_cap_is_refused_naming_it() {
        let p = person();
        let desk = p.shared(&p.desk);
        let s = session(1);
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        let mut huge = desk.list(PROJECT, KEY).unwrap().unwrap().record;
        huge.list.reference = Some("x".repeat(300 * 1024));
        let e = shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| {
            st.adopt([&huge], now());
            Ok(())
        })
        .unwrap()
        .unwrap_err();
        assert_eq!(e.code(), "over_cap");
        assert!(e.to_string().contains("over its cap of 262144"), "{e}");
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));
        let kept = Store::read(&p.desk.dir, now()).unwrap();
        assert_eq!(
            kept.list(PROJECT, KEY).unwrap().reference,
            None,
            "lists.json kept nothing"
        );
    }

    /// R-CST-4: at most 32 unfinished lists a project, counted over the
    /// store's lists, whichever machine made them; a list finished 7 days
    /// ago is removed from the store by the next daemon writing in its
    /// project.
    #[test]
    fn cs04_a_projects_unfinished_lists_are_capped_and_a_list_finished_7_days_ago_is_removed() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let s = session(1);
        let t0 = now();
        let done = Activity::List {
            session_id: s.clone(),
            key: "done".into(),
            title: "Done".into(),
            reference: None,
            tasks: vec![],
            state: Some(ListState::Completed),
            pr: None,
        };
        take(&p.desk.dir, &done, &who(&s, &[&s]), Some(&desk), t0).unwrap();
        for i in 0..gruntas_client::lists::MAX_UNFINISHED_LISTS {
            take(
                &p.desk.dir,
                &list(&s, &format!("k{i}"), vec![]),
                &who(&s, &[&s]),
                Some(&desk),
                t0,
            )
            .unwrap();
        }
        let other = session(2);
        let e = take(
            &p.laptop.dir,
            &list(&other, "one-more", vec![]),
            &who(&other, &[&other]),
            Some(&laptop),
            t0,
        )
        .unwrap_err();
        assert_eq!(e.code(), "over_cap", "{e}");
        assert!(p.read("done").is_some());

        // Eight days on, the desk's holder gone, the laptop's next write in
        // the project removes it.
        p.head(&p.desk, &desk, &[], t0);
        let later = t0 + jiff::SignedDuration::from_hours(8 * 24);
        take(
            &p.laptop.dir,
            &list(&other, "k0", vec![task("x")]),
            &who(&other, &[&other]),
            Some(&laptop),
            later,
        )
        .unwrap();
        assert_eq!(p.read("done"), None);
        assert_eq!(
            p.shared(&p.third).lists(Some(PROJECT)).unwrap().len(),
            gruntas_client::lists::MAX_UNFINISHED_LISTS
        );
    }
}

/// CS05 — Queue offline list edits and upload existing lists.
///
/// The CS04 machines, the desk reaching the stand-in through a proxy the
/// test takes down and brings back: "the stand-in down" as the desk sees
/// it, the other machines still reaching it.
mod cs05 {
    use super::cs04::{KEY, Machine, PROJECT, Person, list, now, person, session, task, who};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::lists::{Choice, DecisionState, Refusal};
    use gruntas_client::protocol::{Attendance, Origin, OriginKind};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::daemon::lists::{Asker, Caller, Claim, Store, take};
    use gruntas_harness::sync::list_outbox;
    use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
    use std::collections::HashSet;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    /// A TCP proxy to the stand-in that refuses and cuts every connection
    /// while `down`.
    struct Proxy {
        url: String,
        down: Arc<AtomicBool>,
        /// Cuts a connection that writes a record, reads still answered.
        writes_down: Arc<AtomicBool>,
    }

    impl Proxy {
        fn to(registry: SocketAddr) -> Proxy {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1", l.local_addr().unwrap());
            let (down, writes_down) = (
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            let (d, w) = (down.clone(), writes_down.clone());
            std::thread::spawn(move || {
                for c in l.incoming() {
                    let Ok(c) = c else { continue };
                    if d.load(Ordering::SeqCst) {
                        continue;
                    }
                    let Ok(up) = TcpStream::connect(registry) else {
                        continue;
                    };
                    for (from, to, writes) in [
                        (
                            c.try_clone().unwrap(),
                            up.try_clone().unwrap(),
                            Some(w.clone()),
                        ),
                        (up, c, None),
                    ] {
                        let d = d.clone();
                        std::thread::spawn(move || pipe(from, to, &d, writes.as_deref()));
                    }
                }
            });
            Proxy {
                url,
                down,
                writes_down,
            }
        }

        fn set_down(&self, down: bool) {
            self.down.store(down, Ordering::SeqCst);
        }
    }

    fn pipe(
        mut from: TcpStream,
        mut to: TcpStream,
        down: &AtomicBool,
        writes: Option<&AtomicBool>,
    ) {
        from.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut buf = [0u8; 16 * 1024];
        loop {
            if down.load(Ordering::SeqCst) {
                let _ = from.shutdown(std::net::Shutdown::Both);
                let _ = to.shutdown(std::net::Shutdown::Both);
                return;
            }
            match from.read(&mut buf) {
                Ok(n)
                    if n > 0
                        && buf.starts_with(b"PUT ")
                        && writes.is_some_and(|w| w.load(Ordering::SeqCst)) =>
                {
                    let _ = from.shutdown(std::net::Shutdown::Both);
                    let _ = to.shutdown(std::net::Shutdown::Both);
                    return;
                }
                Ok(0) => {
                    let _ = to.shutdown(std::net::Shutdown::Write);
                    return;
                }
                Ok(n) if to.write_all(&buf[..n]).is_ok() => {}
                Ok(_) => return,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return,
            }
        }
    }

    /// `m`'s handle on the store through `url`.
    fn shared_via(p: &Person, m: &Machine, url: &str) -> Shared {
        Shared::connect(Keys {
            api: Arc::new(m.client(url)),
            device: m.device.id(),
            signing: m.signing(),
            keys: UserKeys::new(p.user.clone(), []).unwrap(),
            chain: p.chain.clone(),
        })
        .unwrap()
    }

    fn sorted((v, h, mut t): (u64, String, Vec<String>)) -> (u64, String, Vec<String>) {
        t.sort();
        (v, h, t)
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// R-CST-16, D17: with the stand-in down the desk's agent adds a task;
    /// it is kept on the desk and in its outbox. Meanwhile a session the
    /// holder started on the laptop adds another. On reconnect the desk's
    /// lands in the one list, merged by id with the laptop's.
    #[test]
    fn cs05_tasks_added_with_the_stand_in_down_land_on_reconnect_merged_with_another_machines() {
        let p = person();
        let px = Proxy::to(p._registry.addr());
        let (desk, laptop) = (shared_via(&p, &p.desk, &px.url), p.shared(&p.laptop));
        let (s, child) = (session(1), session(2));
        p.head(&p.desk, &desk, &[&s], now());
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();

        px.set_down(true);
        let (l, _) = take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("b")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        assert_eq!(l.tasks.len(), 2, "taken on the desk");
        assert!(list_outbox::pending(&p.desk.dir));
        assert_eq!(
            p.read(KEY).map(|r| r.0),
            Some(1),
            "nothing reached the store"
        );

        let kid = Asker {
            caller: Caller {
                session: child.clone(),
                started_by: Some(s.clone()),
                continues: None,
            },
            project: PROJECT.into(),
            adopts: None,
            here: HashSet::from([child.clone()]),
            hosted: HashSet::from([child.clone()]),
        };
        take(
            &p.laptop.dir,
            &list(&child, KEY, vec![task("c")]),
            &kid,
            Some(&laptop),
            now(),
        )
        .unwrap();
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, s.clone(), ids(&["a", "c"])))
        );

        px.set_down(false);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((3, s.clone(), ids(&["a", "b", "c"]))),
            "one list, both machines' tasks"
        );
        assert_eq!(
            p.shared(&p.third).lists(None).unwrap().len(),
            1,
            "no duplicate"
        );
        assert!(!list_outbox::pending(&p.desk.dir), "the outbox is empty");
        // Sent once: another flush writes nothing.
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(|r| r.0), Some(3));
    }

    /// D22: two machines whose lists.json each hold the key upload one
    /// list: tasks merged by id, every open decision kept, the most
    /// recently updated copy's holder and title winning.
    #[test]
    fn cs05_two_machines_with_one_key_in_their_lists_json_upload_one_list_with_both_sets_of_tasks()
    {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (a, b) = (session(1), session(2));
        let (t1, t2) = (now() - jiff::SignedDuration::from_secs(60), now());
        // Kept before the store, as an older daemon kept them.
        let claim = |holder: &str, title: &str, tasks| Claim {
            title: title.into(),
            reference: None,
            tasks,
            holder: holder.into(),
            started_by: None,
        };
        Store::update(&p.desk.dir, t1, |s| {
            s.put(PROJECT, KEY, claim(&a, "the desk's", vec![task("a"), task("shared")]), t1)?;
            let ask = serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap();
            s.ask(PROJECT, KEY, ask, &a, t1, gruntas_store::new_id).map(|_| ())
        })
        .unwrap()
        .unwrap();
        Store::update(&p.laptop.dir, t2, |s| {
            s.put(
                PROJECT,
                KEY,
                claim(&b, "the laptop's", vec![task("b"), task("shared")]),
                t2,
            )
            .map(|_| ())
        })
        .unwrap()
        .unwrap();

        assert!(list_outbox::pending(&p.desk.dir));
        assert!(list_outbox::flush(&p.desk.dir, now(), &desk));
        assert!(list_outbox::flush(&p.laptop.dir, now(), &laptop));

        let all = p.shared(&p.third).lists(None).unwrap();
        assert_eq!(all.len(), 1, "one list: {all:?}");
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, b.clone(), ids(&["a", "b", "shared"])))
        );
        assert_eq!(
            all[0].record.list.title, "the laptop's",
            "the later copy's title"
        );
        assert_eq!(
            all[0]
                .record
                .decisions
                .iter()
                .map(|d| (d.question.as_str(), d.state))
                .collect::<Vec<_>>(),
            [("Which first?", DecisionState::Open)],
            "the desk's open decision kept"
        );
        // Once: a second start uploads nothing.
        assert!(!list_outbox::pending(&p.desk.dir));
        assert!(list_outbox::flush(&p.desk.dir, now(), &desk));
        assert_eq!(p.read(KEY).map(|r| r.0), Some(2));
    }

    /// D17: the outbox is a file beside lists.json: a daemon that stops
    /// with a change kept sends it after it starts again, from a fresh
    /// handle on the store.
    #[test]
    fn cs05_the_outbox_outlives_a_daemon_restart() {
        let p = person();
        let px = Proxy::to(p._registry.addr());
        let s = session(1);
        {
            let desk = shared_via(&p, &p.desk, &px.url);
            take(
                &p.desk.dir,
                &list(&s, KEY, vec![task("a")]),
                &who(&s, &[&s]),
                Some(&desk),
                now(),
            )
            .unwrap();
            px.set_down(true);
            take(
                &p.desk.dir,
                &list(&s, KEY, vec![task("b")]),
                &who(&s, &[&s]),
                Some(&desk),
                now(),
            )
            .unwrap();
        }
        // The daemon is gone; its outbox is on disk, private.
        let outbox = p.desk.dir.join(list_outbox::OUTBOX);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&outbox).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));

        px.set_down(false);
        let desk = p.shared(&p.desk);
        assert!(list_outbox::pending(&p.desk.dir));
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, s.clone(), ids(&["a", "b"])))
        );
        assert!(!list_outbox::pending(&p.desk.dir));
    }

    /// D17: a replay whose write fails, the registry still answering
    /// reads, stays in the outbox, and lands once writes go through.
    #[test]
    fn cs05_a_replay_whose_write_fails_stays_queued_until_it_lands() {
        let p = person();
        let px = Proxy::to(p._registry.addr());
        let desk = shared_via(&p, &p.desk, &px.url);
        let s = session(1);
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        px.set_down(true);
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("b")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        px.set_down(false);
        px.writes_down.store(true, Ordering::SeqCst);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1), "nothing written");
        assert!(list_outbox::pending(&p.desk.dir), "still queued");
        px.writes_down.store(false, Ordering::SeqCst);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, s.clone(), ids(&["a", "b"])))
        );
        assert!(!list_outbox::pending(&p.desk.dir));
    }

    /// D17: a replay after the list was claimed elsewhere is dropped — the
    /// claimer's list stays as it is — and the session's next list call
    /// says so, once.
    #[test]
    fn cs05_a_replay_after_the_list_was_claimed_elsewhere_is_dropped_and_the_next_gruntas_list_says_so()
     {
        let p = person();
        let px = Proxy::to(p._registry.addr());
        let (desk, laptop) = (shared_via(&p, &p.desk, &px.url), p.shared(&p.laptop));
        let (s, stranger) = (session(1), session(2));
        p.head(&p.desk, &desk, &[&s], now());
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();

        px.set_down(true);
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("b")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        // The desk's head no longer names its session (it went quiet): the
        // laptop's session claims the list.
        p.head(&p.desk, &p.shared(&p.desk), &[], now());
        take(
            &p.laptop.dir,
            &list(&stranger, KEY, vec![task("c")]),
            &who(&stranger, &[&stranger]),
            Some(&laptop),
            now(),
        )
        .unwrap();
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, stranger.clone(), ids(&["a", "c"])))
        );

        px.set_down(false);
        // The session's next list call replays the outbox first: the
        // claimer's list, live on the laptop, stays as it is.
        p.head(&p.laptop, &laptop, &[&stranger], now());
        let e = take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("d")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap_err();
        assert_eq!(
            e,
            Refusal::LiveHolder {
                holder: stranger.clone()
            }
        );
        assert_eq!(
            p.read(KEY).map(sorted),
            Some((2, stranger.clone(), ids(&["a", "c"]))),
            "the replay is dropped"
        );
        assert!(!list_outbox::pending(&p.desk.dir));
        let cached = Store::read(&p.desk.dir, now()).unwrap();
        assert_eq!(
            cached.list(PROJECT, KEY).map(|l| l.holder.session.clone()),
            Some(stranger.clone()),
            "the desk's cache is the store's"
        );

        // gruntas_list reads what it is to be told after the call too.
        let told = list_outbox::told(&p.desk.dir, &s);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(
            told[0].contains(KEY) && told[0].contains("dropped") && told[0].contains(&stranger),
            "{}",
            told[0]
        );
        assert!(list_outbox::told(&p.desk.dir, &s).is_empty(), "said once");
        assert!(
            list_outbox::told(&p.desk.dir, &stranger).is_empty(),
            "to that session only"
        );
    }

    /// D22: an older device's decide, delivered to a new daemon as a host
    /// command, is judged as today (the decide setting; never the asking
    /// session) and the answer lands in the list record.
    #[test]
    fn cs05_an_older_devices_decide_to_a_new_daemon_is_judged_as_today_and_lands_in_the_list_record()
     {
        let p = person();
        let desk = p.shared(&p.desk);
        let s = session(1);
        take(
            &p.desk.dir,
            &list(&s, KEY, vec![task("a")]),
            &who(&s, &[&s]),
            Some(&desk),
            now(),
        )
        .unwrap();
        let ask = gruntas_client::lists::LocalCall::Ask { session: s.clone(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap()) };
        let caller = Caller {
            session: s.clone(),
            ..Caller::default()
        };
        let d = shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| {
            gruntas_harness::daemon::lists::local(
                st,
                &ask,
                &caller,
                Some(PROJECT),
                now(),
                gruntas_store::new_id,
            )
        })
        .unwrap()
        .unwrap()
        .decision
        .unwrap();
        // The daemon's handle, as `gruntas host` installs it.
        let held = std::sync::Mutex::new(Some(desk));
        shared_lists::install(Box::new(move || {
            held.lock()
                .unwrap()
                .take()
                .ok_or_else(|| "connected once".to_string())
        }));

        let sessions = p.desk.dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let from = p.laptop.device.id().to_string();
        let request = |origin: Origin, choice: &str| DecideRequest {
            decision: d.id.clone(),
            choice: Choice::Option(choice.into()),
            origin,
            approval: None,
        };
        // The asking session's own answer is refused, as today.
        let own = Origin {
            kind: OriginKind::Agent,
            session_id: Some(s.clone()),
            device: None,
            attendance: Some(Attendance::Attended),
            via: None,
            role: None,
        };
        let e = gruntas_harness::sync::lists::answer(
            &p.desk.dir,
            &sessions,
            "user",
            &from,
            &request(own, "a"),
            now(),
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(e.code(), "not_permitted", "{e}");
        let open = p.shared(&p.third).list(PROJECT, KEY).unwrap().unwrap();
        assert_eq!(open.record.decisions[0].state, DecisionState::Open);

        // A person's answer passes, and is in the list record.
        let person_origin = Origin {
            kind: OriginKind::Person,
            session_id: None,
            device: Some("laptop".into()),
            attendance: None,
            via: None,
            role: None,
        };
        let answered = gruntas_harness::sync::lists::answer(
            &p.desk.dir,
            &sessions,
            "user",
            &from,
            &request(person_origin, "b"),
            now(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answered.state, DecisionState::Answered);
        let held = p.shared(&p.third).list(PROJECT, KEY).unwrap().unwrap();
        assert_eq!(held.version, open.version + 1);
        let in_store = &held.record.decisions[0];
        assert_eq!(
            (
                in_store.state,
                in_store
                    .answer
                    .as_ref()
                    .map(|a| (a.choice.clone(), a.by.device.clone()))
            ),
            (
                DecisionState::Answered,
                Some((Choice::Option("b".into()), from))
            )
        );
    }
}

/// CS06 — Answer decisions with signed intents and holder rulings.
///
/// The person's desk hosts the holder session, which asked a decision on
/// its list; the laptop is another machine of theirs, the phone a browser
/// with an approval key the desk pinned. Answers are intents in the store
/// (`sync::answers::send`); the desk's daemon rules on and applies them
/// (`sync::answers::rule`, as its feed wakes it), or does not while it is
/// down.
mod cs06 {
    use gruntas_api::Client;
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::lists::{Choice, Decision, DecisionState, LocalCall, NewTask};
    use gruntas_client::protocol::{Activity, OriginKind};
    use gruntas_client::store::fold::Progress;
    use gruntas_client::store::head::{Head, HeadEntry, seal_head};
    use gruntas_client::store::intent::IntentOrigin;
    use gruntas_client::store::{Kind, Writer};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::daemon::lists::{Asker, Caller, take};
    use gruntas_harness::sync::answers::{self, Answering, Holder, Status};
    use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
    use std::collections::HashSet;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;

    const TOKEN: &str = "krowk_sk_cs06";
    const T0: u64 = 1_790_000_000;
    const PROJECT: &str = "github.com/Acme/App";
    const KEY: &str = "integration/central-state";
    /// The holder session on the desk, which asked the decision.
    const HOLDER: &str = "0190f3c2-0000-7000-8000-0000000000a1";
    /// An agent on the laptop, started by no one here.
    const AGENT: &str = "0190f3c2-0000-7000-8000-0000000000b1";

    struct Machine {
        device: DeviceKey,
        signing: [u8; 32],
        key: String,
        dir: PathBuf,
        /// Its head's version and bytes, as its daemon keeps them.
        head: std::sync::Mutex<(u64, Option<Vec<u8>>)>,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            let dir = std::env::temp_dir().join(format!(
                "gruntas-cs06-{name}-{}-{}",
                std::process::id(),
                gruntas_store::new_id()
            ));
            std::fs::create_dir_all(dir.join("home/sessions")).unwrap();
            Machine {
                device: DeviceKey::generate(),
                signing: *SigningKey::generate().secret_bytes(),
                key: format!("{TOKEN}#{name}"),
                dir,
                head: Default::default(),
            }
        }

        fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing).unwrap()
        }

        fn subject(&self, name: &str, kind: DeviceKind) -> Subject {
            Subject {
                kind,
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

        fn sessions(&self) -> PathBuf {
            self.dir.join("home/sessions")
        }
    }

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct Person {
        _registry: gruntas_devregistry::Running,
        url: String,
        desk: Machine,
        laptop: Machine,
        phone: Machine,
        chain: Chain,
        user: UserKey,
        /// The phone's approval key, which the desk pinned.
        approval: SigningKey,
        /// The decision the holder asked: options a and b, reversible.
        decision: String,
    }

    /// The person, their three devices, and the holder's list on the desk
    /// with one open decision, the desk's head naming the holder.
    fn person() -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop, phone) = (
            Machine::new("desk"),
            Machine::new("laptop"),
            Machine::new("phone"),
        );
        let (chain, start) = Chain::start(
            desk.subject("desk", DeviceKind::Device),
            &desk.signing(),
            None,
            T0,
        )
        .unwrap();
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
                desk.device.id().to_string(),
                hex(&user.wrap_to(&desk.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).init_device_list(&init).unwrap();
        let added = vec![
            Change::Add(laptop.subject("laptop", DeviceKind::Device)),
            Change::Add(phone.subject("phone", DeviceKind::Browser)),
        ];
        let (chain, added) = chain
            .batch(&user, added, desk.device.id(), &desk.signing(), T0 + 1)
            .unwrap();
        let wraps = [&laptop, &phone]
            .iter()
            .map(|m| {
                (
                    m.device.id().to_string(),
                    hex(&user.wrap_to(&m.device.public()).unwrap()),
                )
            })
            .collect();
        desk.client(&url)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps,
                start_over: false,
            })
            .unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        phone.client(&url).claim_key_device().unwrap();
        let approval = SigningKey::generate();
        let mut p = Person {
            _registry: registry,
            url,
            desk,
            laptop,
            phone,
            chain,
            user: added.newest,
            approval,
            decision: String::new(),
        };
        p.config(&p.desk, "attended");
        let desk = p.shared(&p.desk);
        p.head(&p.desk, &desk, &[HOLDER], jiff::Timestamp::now());
        let me = Asker {
            caller: Caller {
                session: HOLDER.into(),
                ..Caller::default()
            },
            project: PROJECT.into(),
            adopts: None,
            here: HashSet::from([HOLDER.to_string()]),
            hosted: HashSet::from([HOLDER.to_string()]),
        };
        let list = Activity::List {
            session_id: HOLDER.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![NewTask {
                id: "a".into(),
                title: "a".into(),
                ..NewTask::default()
            }],
            state: None,
            pr: None,
        };
        take(&p.desk.dir, &list, &me, Some(&desk), now()).unwrap();
        let ask = LocalCall::Ask { session: HOLDER.into(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "store", "question": "Which store?", "options": ["json", "sqlite"], "reversible": true })).unwrap()) };
        let caller = Caller {
            session: HOLDER.into(),
            ..Caller::default()
        };
        let reply =
            shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| {
                gruntas_harness::daemon::lists::local(
                    st,
                    &ask,
                    &caller,
                    Some(PROJECT),
                    now(),
                    gruntas_store::new_id,
                )
            })
            .unwrap()
            .unwrap();
        p.decision = reply.decision.unwrap().id;
        p
    }

    fn now() -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    impl Person {
        fn shared(&self, m: &Machine) -> Shared {
            Shared::connect(Keys {
                api: Arc::new(m.client(&self.url)),
                device: m.device.id(),
                signing: m.signing(),
                keys: UserKeys::new(self.user.clone(), []).unwrap(),
                chain: self.chain.clone(),
            })
            .unwrap()
        }

        /// `m`'s config: its `decide` setting, and the phone's approval
        /// key pinned.
        fn config(&self, m: &Machine, decide: &str) {
            let pin = serde_json::json!({ "device": self.phone.device.id().to_string(), "fingerprint": gruntas_client::approval::fingerprint(&self.approval.public().0) });
            let config = serde_json::json!({ "decide": decide, "steer": "attended", gruntas_client::approval::PINS_KEY: [pin] });
            std::fs::write(
                m.dir.join("home").join(gruntas_api::home::CONFIG),
                config.to_string(),
            )
            .unwrap();
        }

        /// `m`'s daemon publishes its head at `at`, naming `sessions` (D8).
        fn head(&self, m: &Machine, shared: &Shared, sessions: &[&str], at: jiff::Timestamp) {
            let keys = UserKeys::new(self.user.clone(), []).unwrap();
            let signing = m.signing();
            let writer = Writer {
                device: m.device.id(),
                signing: &signing,
                keys: &keys,
                current_generation: self.chain.generation(),
            };
            let records = sessions
                .iter()
                .map(|s| HeadEntry {
                    id: shared.ids().session(s).to_string(),
                    kind: Kind::Session,
                    version: 1,
                })
                .collect();
            let head = Head {
                device: m.device.id().to_string(),
                published_at: at.to_string(),
                records,
            };
            let mut held = m.head.lock().unwrap();
            let replaces = held.0;
            let (id, sealed) = seal_head(
                &head,
                replaces + 1,
                held.1.as_deref(),
                shared.ids(),
                &writer,
            )
            .unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &id.to_string(),
                    kind: WireKind::Head,
                    version: replaces + 1,
                    replaces,
                    hint: Hint::None,
                    sealed: &sealed.bytes,
                })
                .unwrap();
            *held = (replaces + 1, Some(sealed.bytes));
        }

        /// The desk's daemon, back or up: one pass of its ruler.
        fn rule(&self) -> Vec<String> {
            self.rule_on(&self.desk, &|s| s == HOLDER, &|s| s == HOLDER)
        }

        /// One pass of `m`'s ruler, its daemon having the sessions `here`
        /// says and having hosted those `hosted` says.
        fn rule_on(
            &self,
            m: &Machine,
            here: &dyn Fn(&str) -> bool,
            hosted: &dyn Fn(&str) -> bool,
        ) -> Vec<String> {
            let shared = self.shared(m);
            let sessions = m.sessions();
            answers::rule(
                &Holder {
                    dir: &m.dir,
                    sessions: &sessions,
                    here,
                    hosted,
                },
                &shared,
                now(),
            )
            .unwrap()
        }

        /// The decision as the store holds it, read from the laptop.
        fn read(&self) -> Decision {
            answers::find(&self.shared(&self.laptop), &self.decision)
                .unwrap()
                .unwrap()
                .1
        }

        /// Where `answer` stands, read from the laptop.
        fn status(&self, answer: &str) -> Status {
            answers::status(&self.shared(&self.laptop), answer, now())
                .unwrap()
                .unwrap()
        }

        /// An agent's answer from `session` on the laptop, its ancestry
        /// `ancestry`.
        fn agent(
            &self,
            session: &str,
            ancestry: &[&str],
            choice: Choice,
        ) -> Result<Status, gruntas_client::lists::Refusal> {
            let origin = IntentOrigin {
                kind: OriginKind::Agent,
                session: Some(session.into()),
                attended: true,
                via: None,
                role: None,
                ancestry: ancestry.iter().map(|s| s.to_string()).collect(),
            };
            answers::send(
                &self.shared(&self.laptop),
                &Answering {
                    decision: self.decision.clone(),
                    choice,
                    origin,
                    verified: false,
                },
                None,
                now(),
            )
            .unwrap()
        }

        /// The person's answer from the phone, signed by its approval key,
        /// `verified` with the passkey or not, made at `at`.
        fn phone(
            &self,
            choice: Choice,
            verified: bool,
            at: jiff::Timestamp,
        ) -> Result<Status, gruntas_client::lists::Refusal> {
            let origin = IntentOrigin {
                kind: OriginKind::Person,
                session: None,
                attended: true,
                via: Some("inbox".into()),
                role: None,
                ancestry: Vec::new(),
            };
            answers::send(
                &self.shared(&self.phone),
                &Answering {
                    decision: self.decision.clone(),
                    choice,
                    origin,
                    verified,
                },
                Some(&self.approval),
                at,
            )
            .unwrap()
        }
    }

    fn a() -> Choice {
        Choice::Option("a".into())
    }

    fn b() -> Choice {
        Choice::Option("b".into())
    }

    fn applied(s: &Status) -> bool {
        matches!(s.progress, Progress::Accepted { applied: true, .. })
    }

    /// D12, R-CST-12: an agent's answer, then a person's before the holder
    /// applies: the person's is applied, the agent's shown as replaced.
    #[test]
    fn cs06_an_agents_answer_then_a_persons_before_apply_applies_the_persons_and_shows_the_agents_replaced()
     {
        let p = person();
        let agents = p.agent(AGENT, &[], a()).unwrap();
        let persons = p.phone(b(), false, now()).unwrap();
        assert_eq!(
            p.status(&persons.answer).progress,
            Progress::Queued,
            "the person's stands, waiting for the desk"
        );
        assert_eq!(p.rule(), vec![p.decision.clone()]);
        let d = p.read();
        assert_eq!(
            (
                d.state,
                d.answer.as_ref().map(|a| (a.choice.clone(), a.by.kind))
            ),
            (DecisionState::Answered, Some((b(), OriginKind::Person)))
        );
        assert!(
            applied(&p.status(&persons.answer)),
            "{:?}",
            p.status(&persons.answer)
        );
        assert_eq!(p.status(&persons.answer).line(), "Accepted by desk");
        assert_eq!(p.status(&agents.answer).progress, Progress::Replaced);
    }

    /// D12: after the holder applied an answer, a person's is refused
    /// already_applied.
    #[test]
    fn cs06_a_persons_answer_after_apply_reads_already_applied() {
        let p = person();
        p.phone(a(), false, now()).unwrap();
        p.rule();
        let e = p.phone(b(), false, now()).unwrap_err();
        assert_eq!(e.code(), "already_applied", "{e}");
        assert_eq!(p.read().answer.unwrap().choice, a());
    }

    /// D13, R-CST-13: the asker, or a session it started on another
    /// machine (named so only by the intent's ancestry), is refused by the
    /// holder, the reason written into the list record.
    #[test]
    fn cs06_the_asker_or_a_session_it_started_on_another_machine_is_refused() {
        let p = person();
        let child = "0190f3c2-0000-7000-8000-0000000000b2";
        let asker = p.agent(HOLDER, &[], a()).unwrap();
        let started = p.agent(child, &[HOLDER], a()).unwrap();
        assert!(p.rule().is_empty());
        for s in [&asker, &started] {
            let st = p.status(&s.answer);
            assert!(
                matches!(&st.progress, Progress::Refused { reason, .. } if reason.contains("asked decision")),
                "{st:?}"
            );
            assert!(st.line().starts_with("Refused by desk: "), "{}", st.line());
        }
        assert_eq!(p.read().state, DecisionState::Open);
        // Anyone else's agent answer is accepted, and applied.
        let other = p.agent(AGENT, &[], b()).unwrap();
        p.rule();
        assert!(applied(&p.status(&other.answer)));
    }

    /// D18, D19: with the holder's machine down, an answer reads Queued
    /// for it, and is applied once it is back.
    #[test]
    fn cs06_an_answer_while_the_holders_machine_is_down_shows_queued_and_is_applied_when_it_returns()
     {
        let p = person();
        // The desk's last head is old: it is asleep.
        let desk = p.shared(&p.desk);
        p.head(
            &p.desk,
            &desk,
            &[HOLDER],
            now() - jiff::SignedDuration::from_hours(1),
        );
        let sent = p.agent(AGENT, &[], a()).unwrap();
        assert_eq!(sent.progress, Progress::Queued);
        assert_eq!(sent.online, Some(false));
        assert!(
            sent.line().starts_with("Queued for desk"),
            "{}",
            sent.line()
        );
        assert_eq!(
            p.read().state,
            DecisionState::Open,
            "nothing reads as answered before the holder"
        );
        // It wakes: its feed carries the intent, its ruler takes it.
        p.head(&p.desk, &desk, &[HOLDER], now());
        assert_eq!(p.rule(), vec![p.decision.clone()]);
        assert_eq!(
            p.read().answer.map(|a| (a.choice, a.by.kind, a.by.session)),
            Some((a(), OriginKind::Agent, Some(AGENT.into())))
        );
        assert_eq!(
            answers::answered_by(&p.read()).as_deref(),
            Some(format!("Answered by an agent ({AGENT})").as_str())
        );
        let st = p.status(&sent.answer);
        assert!(applied(&st) && st.online == Some(true), "{st:?}");
    }

    /// D15, R-CST-14: free text from a remote surface without the passkey
    /// or Face ID at that moment is refused; with it, applied.
    #[test]
    fn cs06_free_text_from_a_remote_surface_without_the_fresh_verification_is_refused() {
        let p = person();
        let unverified = p
            .phone(Choice::Text("use sqlite".into()), false, now())
            .unwrap();
        assert!(p.rule().is_empty());
        let st = p.status(&unverified.answer);
        assert!(
            matches!(&st.progress, Progress::Refused { by: Some(_), code, .. } if code == "step_up_required"),
            "{st:?}"
        );
        assert_eq!(p.read().state, DecisionState::Open);
        let verified = p
            .phone(Choice::Text("use sqlite".into()), true, now())
            .unwrap();
        p.rule();
        assert!(applied(&p.status(&verified.answer)));
        assert_eq!(
            p.read().answer.unwrap().choice,
            Choice::Text("use sqlite".into())
        );
    }

    /// D12: a "person's" answer signed by another machine's daemon (no
    /// approval key, not the holder's machine) is judged as an agent's.
    #[test]
    fn cs06_a_person_answer_signed_by_another_machines_daemon_is_judged_as_an_agents() {
        let p = person();
        let origin = IntentOrigin {
            kind: OriginKind::Person,
            session: None,
            attended: true,
            via: None,
            role: None,
            ancestry: Vec::new(),
        };
        let claim = |choice| {
            answers::send(
                &p.shared(&p.laptop),
                &Answering {
                    decision: p.decision.clone(),
                    choice,
                    origin: origin.clone(),
                    verified: true,
                },
                None,
                now(),
            )
            .unwrap()
            .unwrap()
        };
        let first = claim(a());
        assert_eq!(
            first.progress,
            Progress::Queued,
            "an agent's, waiting for a ruling"
        );
        // As an agent with no session: today's judgement refuses it.
        assert!(p.rule().is_empty());
        assert!(
            matches!(&p.status(&first.answer).progress, Progress::Refused { reason, .. } if reason.contains("names its session")),
            "{:?}",
            p.status(&first.answer)
        );
        // One naming a session is judged as that agent's: accepted, and
        // applied as an agent's answer, never a person's.
        let second = answers::send(
            &p.shared(&p.laptop),
            &Answering {
                decision: p.decision.clone(),
                choice: b(),
                origin: IntentOrigin {
                    session: Some(AGENT.into()),
                    ..origin.clone()
                },
                verified: true,
            },
            None,
            now(),
        )
        .unwrap()
        .unwrap();
        p.rule();
        assert!(applied(&p.status(&second.answer)));
        assert_eq!(p.read().answer.unwrap().by.kind, OriginKind::Agent);
    }

    /// D12: of two persons' answers before the holder applies, the later by
    /// its signed time is applied.
    #[test]
    fn cs06_of_two_person_answers_before_apply_the_later_is_applied() {
        let p = person();
        let later = p.phone(b(), false, now()).unwrap();
        let earlier = p
            .phone(a(), false, now() - jiff::SignedDuration::from_secs(60))
            .unwrap();
        p.rule();
        assert_eq!(p.read().answer.unwrap().choice, b());
        assert!(applied(&p.status(&later.answer)));
        assert_eq!(p.status(&earlier.answer).progress, Progress::Replaced);
    }

    /// D11, R-CST-15: a retracted intent is never applied; an expired one
    /// is refused, its reason said.
    #[test]
    fn cs06_a_retracted_intent_is_never_applied_and_an_expired_one_is_refused_with_its_reason() {
        let p = person();
        let phone = p.shared(&p.phone);
        let sent = p.phone(a(), false, now()).unwrap();
        let retracted = answers::retract(&phone, &sent.answer, now())
            .unwrap()
            .unwrap();
        assert_eq!(retracted.progress, Progress::Retracted);
        // Only its sender retracts it.
        let other = p.agent(AGENT, &[], b()).unwrap();
        assert_eq!(
            answers::retract(&phone, &other.answer, now())
                .unwrap()
                .unwrap_err()
                .code(),
            "not_permitted"
        );
        let eight_days_ago = now() - jiff::SignedDuration::from_hours(8 * 24);
        let expired = p.phone(b(), false, eight_days_ago).unwrap();
        // The agent's is the one applied.
        assert_eq!(p.rule(), vec![p.decision.clone()]);
        assert_eq!(p.read().answer.unwrap().choice, b());
        assert!(applied(&p.status(&other.answer)));
        assert_eq!(p.status(&sent.answer).progress, Progress::Retracted);
        let st = p.status(&expired.answer);
        assert!(
            matches!(&st.progress, Progress::Refused { by: Some(_), reason, .. } if reason.contains("expired")),
            "{st:?}"
        );
        assert_eq!(
            st.line(),
            "Refused by desk: refused by the holder's machine: the answer expired before the holder's machine took it"
        );
        // A retraction after the ruling comes too late.
        let late = answers::retract(&p.shared(&p.laptop), &other.answer, now())
            .unwrap()
            .unwrap_err();
        assert!(
            late.to_string().contains("can no longer be retracted"),
            "{late}"
        );
    }

    /// D13, D16: after a handoff, the old host does not rule while the new
    /// one sleeps; the new one rules once it is back.
    #[test]
    fn cs06_an_old_host_does_not_rule_after_a_handoff_while_the_new_one_sleeps() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        p.head(&p.desk, &desk, &[], now());
        p.head(
            &p.laptop,
            &laptop,
            &[HOLDER],
            now() - jiff::SignedDuration::from_hours(1),
        );
        let sent = p.agent(AGENT, &[], a()).unwrap();
        assert!(
            p.rule_on(&p.desk, &|_| false, &|s| s == HOLDER).is_empty(),
            "the desk hosted it, and no longer does"
        );
        let st = p.status(&sent.answer);
        assert_eq!(
            (st.progress.clone(), st.line()),
            (
                Progress::Queued,
                "Queued for laptop (offline: applied when it is back)".to_string()
            )
        );
        p.head(&p.laptop, &laptop, &[HOLDER], now());
        assert_eq!(
            p.rule_on(&p.laptop, &|s| s == HOLDER, &|s| s == HOLDER),
            vec![p.decision.clone()]
        );
        assert_eq!(p.status(&sent.answer).line(), "Accepted by laptop");
    }

    /// D13, D16: a refusal by an old host is not the new host's word: the
    /// laptop, now hosting the holder and pinning the phone's key, applies
    /// the phone's answer the desk refused as unproved.
    #[test]
    fn cs06_the_new_host_rules_again_on_a_persons_answer_the_old_host_refused() {
        let p = person();
        std::fs::write(
            p.desk.dir.join("home").join(gruntas_api::home::CONFIG),
            r#"{"decide":"attended"}"#,
        )
        .unwrap();
        let sent = p.phone(a(), true, now()).unwrap();
        p.rule();
        assert!(
            matches!(p.status(&sent.answer).progress, Progress::Refused { .. }),
            "{:?}",
            p.status(&sent.answer)
        );
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        p.head(&p.desk, &desk, &[], now());
        p.head(&p.laptop, &laptop, &[HOLDER], now());
        p.config(&p.laptop, "attended");
        assert_eq!(
            p.rule_on(&p.laptop, &|s| s == HOLDER, &|s| s == HOLDER),
            vec![p.decision.clone()]
        );
        assert_eq!(p.status(&sent.answer).line(), "Accepted by laptop");
    }

    /// D12, D19: the new host's own refusal of a person's answer is what
    /// every reader shows, not the old host's nor "queued".
    #[test]
    fn cs06_the_new_hosts_refusal_of_a_persons_answer_stands_on_readers() {
        let p = person();
        for m in [&p.desk, &p.laptop] {
            std::fs::write(
                m.dir.join("home").join(gruntas_api::home::CONFIG),
                r#"{"decide":"attended"}"#,
            )
            .unwrap();
        }
        let sent = p.phone(a(), true, now()).unwrap();
        p.rule();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        p.head(&p.desk, &desk, &[], now());
        p.head(&p.laptop, &laptop, &[HOLDER], now());
        p.rule_on(&p.laptop, &|s| s == HOLDER, &|s| s == HOLDER);
        let st = p.status(&sent.answer);
        assert!(matches!(&st.progress, Progress::Refused { .. }), "{st:?}");
        assert!(st.line().starts_with("Refused by laptop"), "{}", st.line());
    }

    /// D12: an intent's role is its sender's word: an agent's answer
    /// claiming to be the assistant's under a rule is applied as a plain
    /// agent's.
    #[test]
    fn cs06_an_agents_answer_claiming_the_assistants_role_is_applied_without_it() {
        let p = person();
        let origin = IntentOrigin {
            kind: OriginKind::Agent,
            session: Some(AGENT.into()),
            attended: true,
            via: None,
            role: Some(gruntas_client::protocol::OriginRole::Assistant),
            ancestry: Vec::new(),
        };
        answers::send(
            &p.shared(&p.laptop),
            &Answering {
                decision: p.decision.clone(),
                choice: a(),
                origin,
                verified: false,
            },
            None,
            now(),
        )
        .unwrap()
        .unwrap();
        p.rule();
        let by = p.read().answer.unwrap().by;
        assert_eq!((by.kind, by.role), (OriginKind::Agent, None));
    }

    /// D12: an approval key the holder's machine never pinned proves no
    /// person; a retraction another device wrote first under the answer
    /// does not keep its sender from retracting it.
    #[test]
    fn cs06_an_unpinned_approval_key_is_refused_and_a_squatted_retraction_does_not_block_the_sender()
     {
        let mut p = person();
        p.approval = SigningKey::generate();
        let sent = p.phone(a(), true, now()).unwrap();
        p.rule();
        assert!(
            matches!(&p.status(&sent.answer).progress, Progress::Refused { by: Some(_), reason, .. } if reason.contains("approval")),
            "{:?}",
            p.status(&sent.answer)
        );
        assert_eq!(p.read().state, DecisionState::Open);
        // The phone writes a retraction of the laptop's answer before the
        // laptop does: it is not the sender's, and takes no id of the
        // sender's, whose own still lands and counts.
        let next = p.agent(AGENT, &[], b()).unwrap();
        let (laptop, phone) = (p.shared(&p.laptop), p.shared(&p.phone));
        let (squat, squatted) = gruntas_client::store::intent::seal_retraction(
            &next.answer,
            &p.decision,
            &now().to_string(),
            phone.ids(),
            &phone.writer(),
        )
        .unwrap();
        phone
            .put_once(Kind::Retraction, &squat, &squatted.bytes)
            .unwrap();
        assert_eq!(p.status(&next.answer).progress, Progress::Queued);
        assert_eq!(
            answers::retract(&laptop, &next.answer, now())
                .unwrap()
                .unwrap()
                .progress,
            Progress::Retracted
        );
    }

    /// R-CST-17, D22: answering a capable machine's decision writes an
    /// intent and sends it no `decide` host command: the desk's feed
    /// carries none.
    #[test]
    fn cs06_no_decide_host_command_is_sent_to_a_capable_machine() {
        let p = person();
        let sent = p.agent(AGENT, &[], a()).unwrap();
        assert_eq!(sent.progress, Progress::Queued);
        let feed = p
            .desk
            .client(&p.url)
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        assert!(feed.commands.is_empty(), "{:?}", feed.commands);
        assert_eq!(
            feed.records
                .iter()
                .filter(|r| r.kind == WireKind::Answer)
                .count(),
            1
        );
        p.rule();
        assert!(applied(&p.status(&sent.answer)));
    }
}

/// CS07 — Move the change log into the store. alpha's daemon as
/// `boards::tick` runs it: its change log kept by `god::changes::Watch`,
/// handed to its publisher, which writes it as segments its head names;
/// read on bravo as gruntas_changes and the designated daemon read it
/// (`status_store::read`, then `god::changes::after`).
mod cs07 {
    use super::cs03::{Daemon, Person, machine, person, task};
    use gruntas_client::host_command::Change;
    use gruntas_client::status::{Task, TaskState};
    use gruntas_harness::sync::god::changes::{Watch, after};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// A daemon's directory, where its change log is kept.
    fn daemon_dir(p: &Person, name: &str) -> PathBuf {
        let d = p.cache.join(format!("{name}-daemon"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// One tick of `d`'s daemon at `at`, `tasks` on its board: a presence
    /// refresh with it, the board looked at for changes, the log handed
    /// to the publisher, its records written as due.
    fn tick(
        d: &mut Daemon,
        dir: &std::path::Path,
        watch: &mut Watch,
        tasks: Vec<Task>,
        at: Instant,
    ) {
        d.announce(true);
        d.publisher.refreshed();
        watch.observe(dir, &tasks, jiff::Timestamp::now());
        d.publisher.log(watch.log());
        let b = d.board(tasks);
        d.publisher.publish(&b, &d.a, at).unwrap();
    }

    fn states(changes: &[Change], session: &str) -> Vec<TaskState> {
        changes
            .iter()
            .filter(|c| c.session == session)
            .filter_map(|c| c.state)
            .collect()
    }

    #[test]
    fn cs07_working_input_required_working_between_two_looks_shows_all_three_in_gruntas_changes() {
        let mut p = person("cs07-three");
        let dir = daemon_dir(&p, "alpha");
        let mut watch = Watch::default();
        let base = Instant::now();
        tick(
            &mut p.alpha,
            &dir,
            &mut watch,
            vec![task("a-0", TaskState::Working)],
            base,
        );
        // The first look: what it read to is the next since.
        let first = p.bravo.read_from(&p.cache, None);
        let log = machine(&first, &p.alpha)
            .changes
            .clone()
            .expect("read from the store");
        let since = after(log, "").at;
        // Within a few seconds, a session works, asks for input and works
        // again: each a look of the daemon, a second apart, the last
        // write past the segment's coalescing.
        for (i, state) in [
            TaskState::Working,
            TaskState::InputRequired,
            TaskState::Working,
        ]
        .into_iter()
        .enumerate()
        {
            tick(
                &mut p.alpha,
                &dir,
                &mut watch,
                vec![task("a-0", TaskState::Working), task("a-1", state)],
                base + Duration::from_secs(i as u64 + 1),
            );
        }
        tick(
            &mut p.alpha,
            &dir,
            &mut watch,
            vec![
                task("a-0", TaskState::Working),
                task("a-1", TaskState::Working),
            ],
            base + Duration::from_secs(9),
        );
        // The second look: all three, though its session record shows
        // only the last.
        let second = p.bravo.read_from(&p.cache, None);
        let a = machine(&second, &p.alpha);
        assert!(a.reports.is_empty(), "{:?}", a.reports);
        let told = after(a.changes.clone().unwrap(), &since);
        assert_eq!(
            states(&told.changes, "a-1"),
            [
                TaskState::Working,
                TaskState::InputRequired,
                TaskState::Working
            ],
            "{told:?}"
        );
        assert!(
            states(&told.changes, "a-0").is_empty(),
            "nothing before the since: {told:?}"
        );
    }

    /// The stand-in, misbehaving: every feed it answers leaves out alpha's
    /// change-log segments.
    struct NoSegments<'a>(&'a gruntas_api::Client);

    impl gruntas_harness::sync::status_store::Source for NoSegments<'_> {
        fn feed(&self, since: u64) -> Result<gruntas_api::state::Feed, gruntas_api::Error> {
            let mut feed = self.0.state_feed(since, Duration::ZERO)?;
            feed.records
                .retain(|r| r.kind != gruntas_api::state::Kind::Changes);
            Ok(feed)
        }
    }

    /// D8: a segment the head names and the registry withholds is caught
    /// and reported, as a session record is.
    #[test]
    fn cs07_a_withheld_segment_is_caught_by_the_head() {
        let mut p = person("cs07-withheld");
        let dir = daemon_dir(&p, "alpha");
        let mut watch = Watch::default();
        tick(
            &mut p.alpha,
            &dir,
            &mut watch,
            vec![task("a-1", TaskState::Working)],
            Instant::now(),
        );
        let hostile = NoSegments(&p.bravo.a.api);
        let reading = p.bravo.read_from(&p.cache, Some(&hostile));
        let a = machine(&reading, &p.alpha);
        assert!(
            a.reports
                .iter()
                .any(|r| r.contains("withheld 1 of its records")),
            "{:?}",
            a.reports
        );
        assert!(a.changes.as_ref().unwrap().is_empty());
    }

    /// The person's machines as the designated daemon reaches them for
    /// anything it asks: every command recorded, none answered.
    struct Asked {
        online: Vec<String>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    impl gruntas_harness::sync::designated::Fleet for Asked {
        fn online(&self) -> Vec<String> {
            self.online.clone()
        }

        fn ask(
            &self,
            _: &gruntas_client::e2e::DeviceId,
            command: &gruntas_client::host_command::HostCommand,
        ) -> Result<gruntas_client::host_command::HostAnswer, (String, String)> {
            let tag = serde_json::to_value(command)
                .ok()
                .and_then(|v| v["type"].as_str().map(str::to_string))
                .unwrap_or_default();
            self.asked.lock().unwrap().push(tag);
            Err((
                "host_silent".into(),
                "this test's machines answer nothing".into(),
            ))
        }
    }

    /// Each tool called, and what it answered.
    type Results =
        std::sync::Arc<std::sync::Mutex<Vec<(String, Result<serde_json::Value, String>)>>>;

    /// A run fed a script, its calls' results kept.
    struct Scripted {
        script: gruntas_client::assistant::fake::ScriptedRun,
        results: Results,
    }

    impl gruntas_harness::assistant::Adapter for Scripted {
        fn harness(&self) -> &'static str {
            "scripted"
        }
        fn model(&self, _: gruntas_harness::assistant::RunKind) -> Option<String> {
            None
        }
        fn run<'a>(
            &'a self,
            _: &'a gruntas_harness::assistant::Run,
            tools: &'a dyn gruntas_harness::assistant::Tools,
        ) -> gruntas_harness::engine::BoxFuture<
            'a,
            Result<gruntas_harness::assistant::RunEnd, gruntas_harness::assistant::RunError>,
        > {
            Box::pin(async move {
                let ran = self.script.run(&mut |name, args| {
                    let mut call = tools.call(name, args);
                    match std::future::Future::poll(
                        call.as_mut(),
                        &mut std::task::Context::from_waker(std::task::Waker::noop()),
                    ) {
                        std::task::Poll::Ready(r) => r,
                        std::task::Poll::Pending => Err("the tool did not answer at once".into()),
                    }
                });
                self.results
                    .lock()
                    .unwrap()
                    .extend(ran.calls.into_iter().map(|c| (c.call.name, c.result)));
                Ok(gruntas_harness::assistant::RunEnd {
                    tools: self.script.tools(),
                    output: ran.output,
                })
            })
        }
    }

    /// R-CST-19: over ten minutes of looks, the designated daemon (alpha)
    /// collects bravo's changes and reads every list and decision from the
    /// store, its triage run's changes and lists tools too, and asks
    /// neither machine for its lists or changes.
    #[test]
    fn cs07_the_designated_daemon_sends_no_lists_or_changes_command_to_a_capable_machine() {
        use gruntas_client::assistant::{AssistantRecord, DEFAULT_BRIEF, Designation, tool};
        use gruntas_client::lists::NewDecision;
        use gruntas_harness::daemon::lists::{Asker, Caller, take};
        use gruntas_harness::sync::designated::{Designated, FromStore, World};
        use gruntas_harness::sync::records::{Keeper, Reader};
        use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
        use gruntas_harness::sync::status_store;
        use jiff::{SignedDuration, Timestamp};
        use serde_json::json;
        use std::sync::{Arc, Mutex};
        const PROJECT: &str = "github.com/acme/app";
        const HOLDER: &str = "0190f3c2-0000-7000-8000-0000000000b1";
        let mut p = person("cs07-designated");
        let (alpha_dir, bravo_dir) = (daemon_dir(&p, "alpha"), daemon_dir(&p, "bravo"));
        let (mut alpha_watch, mut bravo_watch) = (Watch::default(), Watch::default());
        let base = Instant::now();
        tick(
            &mut p.alpha,
            &alpha_dir,
            &mut alpha_watch,
            vec![task("a-1", TaskState::Working)],
            base,
        );
        tick(
            &mut p.bravo,
            &bravo_dir,
            &mut bravo_watch,
            vec![task(HOLDER, TaskState::Working)],
            base,
        );
        let shared = |d: &Daemon| {
            Shared::connect(Keys {
                api: d.a.api.clone(),
                device: d.a.device,
                signing: gruntas_client::e2e::SigningKey::from_secret(
                    &d.signing.secret_bytes()[..],
                )
                .unwrap(),
                keys: gruntas_client::user_key::UserKeys::new(d.a.keys.newest().clone(), [])
                    .unwrap(),
                chain: d.a.chain.clone(),
            })
            .unwrap()
        };
        let (on_alpha, on_bravo) = (Arc::new(shared(&p.alpha)), shared(&p.bravo));
        // bravo's session holds a list in the store.
        let who = Asker {
            caller: Caller {
                session: HOLDER.into(),
                ..Caller::default()
            },
            project: PROJECT.into(),
            adopts: None,
            here: [HOLDER.to_string()].into(),
            hosted: [HOLDER.to_string()].into(),
        };
        let list = gruntas_client::protocol::Activity::List {
            session_id: HOLDER.into(),
            key: "billing".into(),
            title: "Billing".into(),
            reference: None,
            tasks: Vec::new(),
            state: None,
            pr: None,
        };
        take(&bravo_dir, &list, &who, Some(&on_bravo), Timestamp::now()).unwrap();

        // The assistant designates alpha, reaching both.
        let person_id = p.alpha.a.api.user_id().unwrap();
        let (alpha_id, bravo_id) = (p.alpha.a.device, p.bravo.a.device);
        let t0 = Timestamp::now();
        let record = AssistantRecord {
            epoch: 1,
            designation: Some(Designation {
                device: alpha_id.to_string(),
                account: "claude:work".into(),
                harness: None,
                epoch: 1,
                previous: None,
                reach: vec![alpha_id.to_string(), bravo_id.to_string()],
                lease_start: (t0 - SignedDuration::from_mins(1)).to_string(),
                brief: DEFAULT_BRIEF.into(),
            }),
            ..AssistantRecord::default()
        };
        let registry = gruntas_client::assistant::fake::MemoryRegistry::new();
        let records = registry.as_device(alpha_id);
        let reader = Reader {
            person: &person_id,
            keys: &p.alpha.a.keys,
            chain: &p.alpha.a.chain,
        };
        Keeper::new(alpha_id, None)
            .update_assistant(&records, &reader, &p.alpha.signing, |r| *r = record.clone())
            .unwrap();

        let asked = Asked {
            online: vec![alpha_id.to_string(), bravo_id.to_string()],
            asked: Mutex::default(),
        };
        let results = Arc::new(Mutex::new(Vec::new()));
        let script = gruntas_client::assistant::fake::ScriptedRun::new()
            .call(
                tool::CHANGES,
                json!({ "since": (t0 - SignedDuration::from_hours(1)).to_string() }),
            )
            .call(tool::LISTS, json!({}))
            .call(tool::DECISIONS, json!({}))
            .saying("Looked.");
        let adapter = |_: &Designation| -> Result<
            Box<dyn gruntas_harness::assistant::Adapter>,
            gruntas_harness::assistant::RunError,
        > {
            Ok(Box::new(Scripted {
                script: script.clone(),
                results: results.clone(),
            }))
        };
        let cache = p.cache.join("designated-cache.json");
        let mut daemon = Designated::new(alpha_id, None, jiff::tz::TimeZone::UTC);
        let look = |daemon: &mut Designated, now: Timestamp| {
            let fleet = FromStore::new(
                &asked,
                status_store::Reader {
                    api: &p.alpha.a.api,
                    keys: &p.alpha.a.keys,
                    chain: &p.alpha.a.chain,
                    cache: Some(&cache),
                },
                Some(on_alpha.clone()),
            );
            let w = World {
                me: alpha_id,
                person: &person_id,
                keys: &p.alpha.a.keys,
                chain: &p.alpha.a.chain,
                signing: &p.alpha.signing,
                store: &records,
                fleet: &fleet,
                dir: &alpha_dir,
                adapter: &adapter,
            };
            daemon.look(&w, now)
        };
        let mut ran = look(&mut daemon, t0);
        // Then a decision opens on bravo's list: its change log says so.
        let ask = NewDecision {
            key: "db".into(),
            question: "Which database?".into(),
            options: vec!["Postgres".into(), "SQLite".into()],
            reversible: true,
            ..NewDecision::default()
        };
        shared_lists::update(
            &bravo_dir,
            Timestamp::now(),
            Some(&on_bravo),
            Some(PROJECT),
            |s, _| {
                s.ask(
                    PROJECT,
                    "billing",
                    ask.clone(),
                    HOLDER,
                    Timestamp::now(),
                    || "dec-1".into(),
                )
                .map(|_| ())
            },
        )
        .unwrap()
        .unwrap();
        tick(
            &mut p.bravo,
            &bravo_dir,
            &mut bravo_watch,
            vec![task(HOLDER, TaskState::Working)],
            base + Duration::from_secs(6),
        );
        let mut now = t0;
        while now < t0 + SignedDuration::from_mins(10) {
            now += SignedDuration::from_secs(10);
            ran.extend(look(&mut daemon, now));
        }
        assert!(
            asked
                .asked
                .lock()
                .unwrap()
                .iter()
                .all(|c| c != "lists" && c != "changes"),
            "{:?}",
            asked.asked.lock().unwrap()
        );
        assert!(
            !ran.is_empty() && ran.iter().all(|r| r.ended.is_ok()),
            "the decision opened started a run: {ran:?}"
        );
        let results = results.lock().unwrap();
        let result = |name: &str| {
            results
                .iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, r)| r.as_ref().ok())
                .cloned()
                .unwrap_or_else(|| panic!("{name}: {results:?}"))
        };
        let changes = result(tool::CHANGES).to_string();
        assert!(
            changes.contains("decisionOpened"),
            "bravo's changes, from the store: {changes}"
        );
        assert!(
            result(tool::LISTS).to_string().contains("Billing"),
            "{results:?}"
        );
        let decisions = result(tool::DECISIONS);
        let d = decisions["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["decision"]["question"] == "Which database?")
            .unwrap_or_else(|| panic!("{decisions}"));
        assert_eq!(
            d["machine"],
            bravo_id.to_string(),
            "the machine hosting its holder, which judges it: {d}"
        );
    }

    #[test]
    fn cs07_an_offline_machines_changes_up_to_its_last_head_are_listed_marked_last_known() {
        let mut p = person("cs07-offline");
        let dir = daemon_dir(&p, "alpha");
        let mut watch = Watch::default();
        let base = Instant::now();
        tick(
            &mut p.alpha,
            &dir,
            &mut watch,
            vec![task("a-1", TaskState::Working)],
            base,
        );
        tick(
            &mut p.alpha,
            &dir,
            &mut watch,
            vec![task("a-1", TaskState::InputRequired)],
            base + Duration::from_secs(6),
        );
        // Stopped: its presence withdrawn, its records left.
        p.alpha.a.api.delete_presence().unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let a = machine(&reading, &p.alpha);
        let live = a.live.as_ref().unwrap();
        assert!(
            !live.fresh && live.head_received_at.is_some(),
            "last known, from its head: {a:?}"
        );
        assert!(
            a.reports.is_empty(),
            "every segment its head names was served: {:?}",
            a.reports
        );
        let told = after(a.changes.clone().unwrap(), "");
        assert_eq!(
            states(&told.changes, "a-1"),
            [TaskState::Working, TaskState::InputRequired]
        );
    }
}

// CS08 — Deliver host commands over the daemon's long-poll: its two
// criteria are tested where a daemon's feed thread runs whole, in
// `tests/sync_attach.rs` — `r_cst_18_a_message_to_an_idle_session_arrives_within_2_seconds`
// and `d20_a_dropped_poll_reconnects_and_its_command_runs_once` — so no
// pending placeholder is kept here (CS10).

/// CS09 — Run the inbox and push from the store. A browser device, paired
/// as the key origin pairs one, drives the module the inbox runs
/// (`gruntas_wasm::device::Browser`, natively) against the stand-in: its
/// own signed requests, sent as the inbox sends them.
pub(crate) mod cs09 {
    use gruntas_api::Client;
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, SignedEntry, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex, unhex};
    use gruntas_client::host_command::{self, HostCommand};
    use gruntas_client::lists::Choice;
    use gruntas_client::pairing::{PairA, PeerKind};
    use gruntas_client::pairing_payload;
    use gruntas_client::protocol::OriginKind;
    use gruntas_client::status::{Task, TaskMetadata, TaskState, TaskStatus};
    use gruntas_client::store::fold::{self, ListRecord, Ruling, Verdict};
    use gruntas_client::store::head::{Head, HeadEntry, seal_head};
    use gruntas_client::store::intent::{self, AnswerIntent, IntentOrigin, PersonKey};
    use gruntas_client::store::session::{SessionRecord, seal_session};
    use gruntas_client::store::{self, IdKey, Kind, RecordId, Stored, Writer, id_key};
    use gruntas_client::user_key::UserKeys;
    use gruntas_wasm::device::{Browser, CommandRequest, SignedRequest};
    use serde_json::{Value, json};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const TOKEN: &str = "krowk_sk_cs09";
    const T0: u64 = 1_790_000_000;
    const PROJECT: &str = "github.com/acme/app";
    const SESSION: &str = "0190f3c2-0000-7000-8000-0000000000bb";
    pub(crate) const SEED: [u8; 32] = [7; 32];

    pub(crate) struct Machine {
        pub(crate) device: DeviceKey,
        pub(crate) signing: SigningKey,
        key: String,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            Machine {
                device: DeviceKey::generate(),
                signing: SigningKey::generate(),
                key: format!("{TOKEN}#{name}"),
            }
        }
        fn subject(&self, name: &str) -> Subject {
            Subject {
                kind: DeviceKind::Device,
                name: name.into(),
                os: "linux".into(),
                device: self.device.public(),
                signing: self.signing.public(),
            }
        }
        pub(crate) fn client(&self, url: &str) -> Client {
            Client::new(url, &self.key).signed_by(
                DeviceSigner::new(
                    self.device.id(),
                    SigningKey::from_secret(&self.signing.secret_bytes()[..]).unwrap(),
                )
                .shared(),
            )
        }
    }

    /// The stand-in, two machines, the person's keys, and a paired browser.
    pub(crate) struct Person {
        registry: gruntas_devregistry::Running,
        pub(crate) url: String,
        pub(crate) user: String,
        pub(crate) desk: Machine,
        laptop: Machine,
        pub(crate) chain: Chain,
        pub(crate) keys: UserKeys,
        ids: IdKey,
        /// The browser's slots as the key origin keeps them.
        slots: Vec<(String, Vec<u8>)>,
    }

    fn entries(b: &[SignedEntry]) -> Vec<(String, String)> {
        b.iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect()
    }

    pub(crate) fn person() -> (Person, Browser) {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop) = (Machine::new("desk"), Machine::new("laptop"));
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing, None, T0).unwrap();
        let init = ListPost {
            entries: entries(&start.entries),
            links: Vec::new(),
            wraps: vec![(
                desk.device.id().to_string(),
                hex(&start.newest.wrap_to(&desk.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain
            .batch(
                &start.newest,
                vec![Change::Add(laptop.subject("laptop"))],
                desk.device.id(),
                &desk.signing,
                T0 + 1,
            )
            .unwrap();
        let append = ListPost {
            entries: entries(&added.entries),
            links: Vec::new(),
            wraps: vec![(
                laptop.device.id().to_string(),
                hex(&start.newest.wrap_to(&laptop.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).append_device_list(&append).unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        let keys = UserKeys::new(added.newest.clone(), added.links.clone()).unwrap();
        let user = desk.client(&url).user_id().unwrap();
        let mut all = [start.entries, added.entries].concat();

        // The browser pairs as device B with the desk, which adds it to the
        // list and publishes it.
        let origin = registry.url().trim_end_matches('/').to_string();
        let mut b = Browser::new(&origin).unwrap();
        let a = PairA::new(PeerKind::SamePersonDevice, &user, desk.device.id()).unwrap();
        let hello = b
            .pair_start(
                "Firefox",
                "linux",
                &user,
                &desk.device.id().to_string(),
                &a.code().to_string(),
                None,
            )
            .unwrap();
        let (await_confirm, spake) = a.receive_hello(&hello).unwrap();
        let confirmed = await_confirm
            .receive_confirm(&b.pair_receive_spake(&spake).unwrap())
            .unwrap();
        let new = confirmed.device().clone();
        let browser = Subject {
            kind: DeviceKind::Browser,
            name: new.name.clone(),
            os: new.os.clone(),
            device: new.device,
            signing: new.signing,
        };
        let (chain, batch) = chain
            .batch(
                keys.newest(),
                vec![Change::Add(browser)],
                desk.device.id(),
                &desk.signing,
                T0 + 2,
            )
            .unwrap();
        all.extend(batch.entries.clone());
        let wrap = batch
            .wraps
            .iter()
            .find(|(d, _)| *d == new.id())
            .unwrap()
            .1
            .clone();
        let payload = pairing_payload::seal(
            &all,
            &keys,
            chain.generation(),
            &wrap,
            &desk.signing.public(),
            None,
            false,
            &[],
        );
        let (await_ack, reply) = confirmed.approve(&payload).unwrap();
        b.pair_receive_reply(&reply).unwrap();
        let slots: Vec<(String, Vec<u8>)> = b
            .take_writes()
            .into_iter()
            .filter_map(|w| Some((w.slot.to_string(), w.bytes?.to_vec())))
            .collect();
        await_ack
            .receive_ack(&b.pair_acknowledge().unwrap())
            .unwrap();
        desk.client(&url)
            .append_device_list(&ListPost {
                entries: entries(&batch.entries),
                links: Vec::new(),
                wraps: vec![(new.id().to_string(), hex(&wrap))],
                start_over: false,
            })
            .unwrap();

        // The desk mints the store's id key, as a daemon's first write does.
        let ids = IdKey::mint();
        let p = Person {
            registry,
            url,
            user,
            desk,
            laptop,
            chain,
            keys,
            ids,
            slots,
        };
        let sealed = id_key::seal(&p.ids, &p.user, 1, &p.writer(&p.desk)).unwrap();
        p.desk
            .client(&p.url)
            .put_person_record(gruntas_api::state::ID_KEY, &sealed, 1, 0)
            .unwrap();
        (p, b)
    }

    impl Person {
        fn writer<'a>(&'a self, m: &'a Machine) -> Writer<'a> {
            Writer {
                device: m.device.id(),
                signing: &m.signing,
                keys: &self.keys,
                current_generation: self.chain.generation(),
            }
        }

        /// A fresh module with the browser's kept slots: a reload.
        fn reload(&self) -> Browser {
            let mut b = Browser::new(self.registry.url().trim_end_matches('/')).unwrap();
            for (slot, bytes) in &self.slots {
                b.load_slot(slot, bytes).unwrap();
            }
            b
        }

        /// `m` publishes `session`'s record (at `version`, replacing
        /// `previous`) and its head naming it.
        #[allow(clippy::too_many_arguments)]
        fn host(
            &self,
            m: &Machine,
            version: u64,
            previous: Option<&[u8]>,
            head_version: u64,
            head_previous: Option<&[u8]>,
            state: TaskState,
            hint: Hint,
        ) -> (Vec<u8>, Vec<u8>) {
            let now = jiff::Timestamp::now().to_string();
            let task = Task {
                id: SESSION.into(),
                status: TaskStatus {
                    state,
                    message: None,
                    timestamp: now.clone(),
                },
                history: Vec::new(),
                metadata: TaskMetadata::default(),
            };
            let (sid, sealed) = seal_session(
                &SessionRecord {
                    device: m.device.id().to_string(),
                    published_at: now.clone(),
                    task,
                },
                version,
                previous,
                &self.ids,
                &self.writer(m),
            )
            .unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &sid.to_string(),
                    kind: WireKind::Session,
                    version,
                    replaces: version - 1,
                    hint,
                    sealed: &sealed.bytes,
                })
                .unwrap();
            let head = Head {
                device: m.device.id().to_string(),
                published_at: now,
                records: vec![HeadEntry {
                    id: sid.to_string(),
                    kind: Kind::Session,
                    version,
                }],
            };
            let (hid, head_sealed) = seal_head(
                &head,
                head_version,
                head_previous,
                &self.ids,
                &self.writer(m),
            )
            .unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &hid.to_string(),
                    kind: WireKind::Head,
                    version: head_version,
                    replaces: head_version - 1,
                    hint: Hint::None,
                    sealed: &head_sealed.bytes,
                })
                .unwrap();
            (sealed.bytes, head_sealed.bytes)
        }

        fn list_id(&self) -> RecordId {
            self.ids.list(&self.ids.canonical_project(PROJECT), "cs09")
        }

        /// The list held by `SESSION`, written by `m` at `version`.
        fn list(
            &self,
            m: &Machine,
            version: u64,
            previous: Option<&[u8]>,
            record: &ListRecord,
        ) -> Vec<u8> {
            let id = self.list_id();
            let hint = if record
                .decisions
                .iter()
                .any(|d| d.state == gruntas_client::lists::DecisionState::Open)
            {
                Hint::NeedsYou
            } else {
                Hint::None
            };
            let sealed = store::seal(
                &store::Write {
                    kind: Kind::List,
                    id,
                    version,
                    previous,
                    body: &serde_json::to_vec(record).unwrap(),
                },
                &self.writer(m),
            )
            .unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &id.to_string(),
                    kind: WireKind::List,
                    version,
                    replaces: version - 1,
                    hint,
                    sealed: &sealed.bytes,
                })
                .unwrap();
            sealed.bytes
        }
    }

    fn record(question: &str, state: &str, rulings: Vec<Ruling>) -> ListRecord {
        let at = "2026-12-04T08:00:00Z";
        serde_json::from_value(json!({
            "list": {"project": PROJECT, "key": "cs09", "title": "Inbox from the store", "state": "working", "holder": {"session": SESSION, "since": at}, "tasks": [], "createdAt": at, "updatedAt": at},
            "decisions": [{"id": "d-1", "key": "key-d-1", "project": PROJECT, "list": "cs09", "question": question, "options": [{"id": "a", "label": "central"}, {"id": "b", "label": "per machine"}], "reversible": true, "openedBy": "0190f3c2-0000-7000-8000-0000000000aa", "openedAt": at, "state": state}],
            "rulings": rulings,
        }))
        .unwrap()
    }

    /// The browser's signed request, sent as the inbox's `fetch` sends it.
    pub(crate) fn send(p: &Person, r: &SignedRequest) -> (u16, Value) {
        let host = p
            .registry
            .url()
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_string();
        let mut s = std::net::TcpStream::connect(&host).unwrap();
        let body = r.body.clone().unwrap_or_default();
        // The person's session, which speaks for no device: a browser's
        // request is its signature's (the stand-in's D14).
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAuthorization: Bearer {TOKEN}#session\r\nContent-Length: {}\r\n",
            r.method,
            r.target,
            body.len()
        );
        if r.body.is_some() {
            head.push_str("Content-Type: application/json\r\n");
        }
        for (k, v) in &r.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        s.write_all(format!("{head}\r\n{body}").as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let text = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        // A chunked answer: its one chunk's JSON.
        let json = text.find('{').map_or("null", |i| {
            &text[i..text.rfind('}').map_or(text.len(), |j| j + 1)]
        });
        (status, serde_json::from_str(json).unwrap_or(Value::Null))
    }

    pub(crate) fn now_ms() -> i64 {
        jiff::Timestamp::now().as_millisecond()
    }

    pub(crate) fn get(p: &Person, b: &mut Browser, target: &str) -> Value {
        let r = b.sign_request("GET", target, now_ms()).unwrap();
        let (status, body) = send(p, &r);
        assert_eq!(status, 200, "{target}: {body}");
        body
    }

    /// The id key's record, read by the browser, and the view.
    pub(crate) fn keyed(p: &Person, b: &mut Browser) {
        let held = get(p, b, &format!("/v1/users/{}/records/id_key", p.user));
        let (sealed, revision) = (
            unhex(held["record"]["sealed"].as_str().unwrap()).unwrap(),
            held["record"]["revision"].as_u64().unwrap(),
        );
        b.store_keys(Some((&sealed, revision)), None, now_ms())
            .unwrap();
    }

    /// The feed from the browser's cursor, applied, as the inbox's loop
    /// does: pages until none is cut.
    pub(crate) fn catch_up(p: &Person, b: &mut Browser, from: u64) -> Value {
        let mut since = from;
        loop {
            let r = b
                .sign_request(
                    "GET",
                    &format!("/v1/users/{}/state/feed?since={since}&wait=0", p.user),
                    now_ms(),
                )
                .unwrap();
            let (status, body) = send(p, &r);
            assert_eq!(status, 200, "{body}");
            let view = serde_json::to_value(
                b.store_feed(since, body.to_string().as_bytes(), now_ms())
                    .unwrap(),
            )
            .unwrap();
            since = view["cursor"].as_u64().unwrap();
            if view["more"] != true {
                return view;
            }
        }
    }

    pub(crate) fn mine(view: &Value) -> Vec<(String, Option<String>)> {
        view["lists"][0]["decisions"][0]["answers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["mine"] == true)
            .map(|a| {
                (
                    a["state"].as_str().unwrap().to_string(),
                    a["reason"].as_str().map(String::from),
                )
            })
            .collect()
    }

    /// D20: a reload draws the store from the cache the key origin kept,
    /// before any network answer, then the feed brings what changed since.
    #[test]
    fn cs09_the_inbox_renders_from_cache_before_the_network_answers_then_catches_up_from_the_feed()
    {
        let (p, mut b) = person();
        p.host(&p.desk, 1, None, 1, None, TaskState::Working, Hint::None);
        let v1 = p.list(
            &p.desk,
            1,
            None,
            &record("Which store?", "open", Vec::new()),
        );
        b.store_open(&p.user, None, now_ms()).unwrap();
        keyed(&p, &mut b);
        let view = catch_up(&p, &mut b, 0);
        assert_eq!(
            view["lists"][0]["decisions"][0]["decision"]["question"],
            "Which store?"
        );
        assert_eq!(
            (
                view["lists"][0]["holderName"].as_str(),
                view["lists"][0]["holderOnline"].as_bool()
            ),
            (Some("desk"), Some(true))
        );
        let cache = b.store_cache().unwrap();

        // The page reloads: the cache alone draws the list and the desk's
        // session, the registry not asked yet.
        let mut again = p.reload();
        let view = serde_json::to_value(again.store_open(&p.user, Some(&cache), now_ms()).unwrap())
            .unwrap();
        assert_eq!(
            view["lists"][0]["decisions"][0]["decision"]["question"], "Which store?",
            "drawn from the cache: {view}"
        );
        let desk = view["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "desk")
            .unwrap();
        assert_eq!(desk["board"]["tasks"][0]["id"], SESSION);

        // Meanwhile the question was asked again: the feed brings it.
        p.list(
            &p.desk,
            2,
            Some(&v1),
            &record("Which store, now?", "open", Vec::new()),
        );
        let view = catch_up(&p, &mut again, view["cursor"].as_u64().unwrap());
        assert_eq!(
            view["lists"][0]["decisions"][0]["decision"]["question"],
            "Which store, now?"
        );
    }

    /// D11, D12, D19: an answer from the inbox is an intent this browser
    /// signs and its approval key approves; the fold reads it as the
    /// person's; it shows Sent, then Queued for the desk, then Accepted by
    /// it; an agent's answer the holder refused reads its ruling's reason.
    #[test]
    fn cs09_an_inbox_answer_is_a_signed_intent_the_fold_accepts_and_shows_sent_queued_then_the_ruling()
     {
        let (p, mut b) = person();
        p.host(
            &p.desk,
            1,
            None,
            1,
            None,
            TaskState::InputRequired,
            Hint::None,
        );
        let v1 = p.list(
            &p.desk,
            1,
            None,
            &record("Which store?", "open", Vec::new()),
        );
        b.store_open(&p.user, None, now_ms()).unwrap();
        keyed(&p, &mut b);
        let view = catch_up(&p, &mut b, 0);
        // The browser's approval key, in the person's record, as /inbox puts it.
        let put = b.approval_key_put(&p.user, &SEED, None, now_ms()).unwrap();
        assert_eq!(send(&p, &put.request).0, 200);
        let held = get(
            &p,
            &mut b,
            &format!("/v1/users/{}/records/approvalKeys", p.user),
        );
        b.store_keys(
            None,
            Some((
                &unhex(held["record"]["sealed"].as_str().unwrap()).unwrap(),
                held["record"]["revision"].as_u64().unwrap(),
            )),
            now_ms(),
        )
        .unwrap();

        let list = p.list_id().to_string();
        let answer = b
            .store_answer(
                &p.user,
                &list,
                "d-1",
                &Choice::Option("a".into()),
                Some(&SEED),
                Some("telegram".into()),
                now_ms(),
            )
            .unwrap();
        assert_eq!(
            mine(&serde_json::to_value(b.store_view(now_ms()).unwrap()).unwrap()),
            [("sent".to_string(), None)]
        );
        assert_eq!(send(&p, &answer.request).0, 200, "the registry takes it");
        let view = catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        assert_eq!(mine(&view), [("queued".to_string(), None)]);
        assert_eq!(
            (
                view["lists"][0]["holderName"].as_str(),
                view["lists"][0]["decisions"][0]["effective"]["by"].as_str()
            ),
            (Some("desk"), Some("person"))
        );

        // The holder's daemon reads it as the fold does: the person's, by
        // the browser's approval key, standing over nothing.
        let feed = p
            .desk
            .client(&p.url)
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        let stored = feed
            .records
            .iter()
            .find(|r| r.kind == WireKind::Answer)
            .unwrap();
        let stored = Stored {
            id: RecordId::parse(&stored.id).unwrap(),
            kind: Kind::Answer,
            version: 1,
            sealed: stored.sealed.clone(),
        };
        let r = store::Reader {
            keys: &p.keys,
            chain: &p.chain,
        };
        let opened = intent::open_answer(&stored, &p.user, &p.ids, &r).unwrap();
        let approval = SigningKey::from_secret(&SEED).unwrap().public();
        let keys = [PersonKey {
            device: opened.signer,
            key: approval,
        }];
        let cx = fold::Context {
            list: &p.list_id(),
            holder_device: Some(p.desk.device.id()),
            approval_keys: &keys,
            now: jiff::Timestamp::now(),
        };
        let folded = fold::fold(
            &record("Which store?", "open", Vec::new()),
            std::slice::from_ref(&opened),
            &cx,
        );
        let effective = folded[0].effective.as_ref().unwrap();
        assert_eq!(
            (effective.by, effective.applied, &effective.choice),
            (fold::By::Person, false, &Choice::Option("a".into()))
        );

        // An agent's answer from the laptop, which the desk refuses; then
        // the desk applies the person's.
        let agent = AnswerIntent {
            format: intent::INTENT_V1,
            user: p.user.clone(),
            list: list.clone(),
            decision: "d-1".into(),
            question: hex(&intent::question_hash(
                &record("Which store?", "open", Vec::new()).decisions[0],
            )),
            choice: Choice::Option("b".into()),
            device: p.laptop.device.id().to_string(),
            origin: IntentOrigin {
                kind: OriginKind::Agent,
                session: Some("0190f3c2-0000-7000-8000-0000000000cc".into()),
                attended: false,
                via: None,
                role: None,
                ancestry: Vec::new(),
            },
            basis: None,
            generation: p.chain.generation(),
            answer: hex(&intent::answer_id()),
            created_at: jiff::Timestamp::now().to_string(),
            not_after: (jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24)).to_string(),
            verified: false,
        };
        let (aid, sealed) =
            intent::seal_intent(&agent, None, &p.ids, &p.writer(&p.laptop)).unwrap();
        p.laptop
            .client(&p.url)
            .put_state_record(&Put {
                id: &aid.to_string(),
                kind: WireKind::Answer,
                version: 1,
                replaces: 0,
                hint: Hint::None,
                sealed: &sealed.bytes,
            })
            .unwrap();
        let at = jiff::Timestamp::now().to_string();
        let mut rulings = vec![Ruling {
            answer: agent.answer.clone(),
            decision: "d-1".into(),
            verdict: Verdict::Refused {
                reason: "the asker's own session can't answer its question".into(),
            },
            by: p.desk.device.id().to_string(),
            at: at.clone(),
        }];
        let v2 = p.list(
            &p.desk,
            2,
            Some(&v1),
            &record("Which store?", "open", rulings.clone()),
        );
        let view = catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        let refused = view["lists"][0]["decisions"][0]["answers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["answer"] == agent.answer.as_str())
            .unwrap()
            .clone();
        assert_eq!(
            (refused["state"].as_str(), refused["mine"].as_bool()),
            (Some("refused"), Some(false))
        );
        assert!(
            refused["reason"]
                .as_str()
                .unwrap()
                .contains("the asker's own session can't answer"),
            "{refused}"
        );
        assert_eq!(
            mine(&view),
            [("queued".to_string(), None)],
            "the person's still stands"
        );
        rulings.push(Ruling {
            answer: opened_answer(&opened),
            decision: "d-1".into(),
            verdict: Verdict::Applied,
            by: p.desk.device.id().to_string(),
            at,
        });
        p.list(
            &p.desk,
            3,
            Some(&v2),
            &record("Which store?", "applied", rulings),
        );
        let view = catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        assert_eq!(mine(&view), [("accepted".to_string(), None)]);
        assert_eq!(
            view["lists"][0]["decisions"][0]["effective"]["state"],
            "accepted"
        );
    }

    fn opened_answer(a: &intent::Answered) -> String {
        match &a.what {
            intent::Answer::Intent { intent, .. } => intent.answer.clone(),
            intent::Answer::Retraction { answer, .. } => answer.clone(),
        }
    }

    /// D15, R-CST-14: with no passkey or Face ID ceremony's seed nothing is
    /// sealed: free text, or an option, never reaches the registry.
    #[test]
    fn cs09_free_text_without_the_passkey_ceremony_cannot_be_sent() {
        let (p, mut b) = person();
        p.host(
            &p.desk,
            1,
            None,
            1,
            None,
            TaskState::InputRequired,
            Hint::None,
        );
        p.list(
            &p.desk,
            1,
            None,
            &record("Which store?", "open", Vec::new()),
        );
        b.store_open(&p.user, None, now_ms()).unwrap();
        keyed(&p, &mut b);
        catch_up(&p, &mut b, 0);
        let list = p.list_id().to_string();
        for choice in [
            Choice::Text("central, with a cache".into()),
            Choice::Option("a".into()),
        ] {
            let e = b
                .store_answer(&p.user, &list, "d-1", &choice, None, None, now_ms())
                .err()
                .unwrap();
            assert!(e.contains("passkey or Face ID"), "{e}");
            assert!(
                b.store_answer(&p.user, &list, "d-1", &choice, Some(&[]), None, now_ms())
                    .is_err(),
                "an empty seed is none"
            );
        }
        let held = p
            .desk
            .client(&p.url)
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        assert!(
            !held.records.iter().any(|r| r.kind == WireKind::Answer),
            "no answer was written"
        );
        assert!(
            mine(&serde_json::to_value(b.store_view(now_ms()).unwrap()).unwrap()).is_empty(),
            "nothing shows sent"
        );
    }

    /// D10, R-CST-20: a list asking the person and a session that finished
    /// each push fixed text and the item's link, and nothing of the record.
    #[test]
    fn cs09_a_push_contains_no_record_content() {
        let (p, _b) = person();
        let question = "Ship the 7f3a9 migration to prod-eu-west?";
        let (s1, h1) = p.host(&p.desk, 1, None, 1, None, TaskState::Working, Hint::None);
        let v1 = p.list(&p.desk, 1, None, &record(question, "open", Vec::new()));
        // Rewritten while the decision waits: pushed once.
        p.list(&p.desk, 2, Some(&v1), &record(question, "open", Vec::new()));
        p.host(
            &p.desk,
            2,
            Some(&s1),
            2,
            Some(&h1),
            TaskState::Completed,
            Hint::Finished,
        );
        let raw = {
            let host = p
                .registry
                .url()
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_string();
            let mut s = std::net::TcpStream::connect(&host).unwrap();
            s.write_all(
                format!("GET /_pushes HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let body: Value =
            serde_json::from_str(&raw[raw.find('{').unwrap()..=raw.rfind('}').unwrap()]).unwrap();
        let pushes = body["pushes"].as_array().unwrap();
        let sid = p.ids.session(SESSION);
        assert_eq!(
            pushes
                .iter()
                .map(|x| (
                    x["text"].as_str().unwrap(),
                    x["link"].as_str().unwrap().to_string()
                ))
                .collect::<Vec<_>>(),
            [
                (
                    "A decision needs you",
                    format!("https://keys.gruntas.com/inbox?item={}", p.list_id())
                ),
                (
                    "An agent finished",
                    format!("https://keys.gruntas.com/inbox?item={sid}")
                )
            ]
        );
        for leak in [
            "7f3a9",
            "prod-eu",
            "migration",
            "acme",
            "cs09",
            "Inbox from the store",
            SESSION,
            "desk",
        ] {
            assert!(!raw.contains(leak), "a push carries {leak:?}: {raw}");
        }
        // The contract gruntas/cloud's registry sends by says the same.
        assert_eq!(
            gruntas_api::state::push(Hint::NeedsYou, Some(Hint::None), "ab").map(|x| x.text),
            Some("A decision needs you")
        );
        assert_eq!(
            gruntas_api::state::push(Hint::NeedsYou, Some(Hint::NeedsYou), "ab"),
            None
        );
    }

    /// D16, D18: the holder's machine off for ten minutes, the inbox offers
    /// to continue the session on another machine; the continue is a take
    /// from the synced log in the laptop's clone of the list's project; the
    /// laptop then hosts the session, which keeps its id, so the list, with
    /// no write of its own, shows held there and online.
    #[test]
    fn cs09_continue_on_another_machine_with_the_holders_machine_off_moves_the_session_and_the_list_follows()
     {
        let (p, mut b) = person();
        let (s1, _) = p.host(
            &p.desk,
            1,
            None,
            1,
            None,
            TaskState::InputRequired,
            Hint::None,
        );
        p.list(
            &p.desk,
            1,
            None,
            &record("Which store?", "open", Vec::new()),
        );
        b.store_open(&p.user, None, now_ms()).unwrap();
        keyed(&p, &mut b);
        let view = catch_up(&p, &mut b, 0);
        assert_eq!(view["lists"][0]["continueOffered"], false, "the desk is up");
        let laptop = p.laptop.device.id().to_string();
        let ask = |b: &mut Browser| {
            b.seal_host_command(
                &p.user,
                &laptop,
                &CommandRequest::Continue {
                    session: SESSION.into(),
                    project: PROJECT.into(),
                    via: None,
                },
                now_ms(),
            )
        };

        // The desk sleeps: eleven minutes on, by the browser's clock.
        let later = now_ms() + 11 * 60_000;
        let view = serde_json::to_value(b.store_view(later).unwrap()).unwrap();
        let l = &view["lists"][0];
        assert_eq!(
            (
                l["holderName"].as_str(),
                l["holderOnline"].as_bool(),
                l["continueOffered"].as_bool()
            ),
            (Some("desk"), Some(false), Some(true))
        );
        assert!(l["holderOfflineMs"].as_i64().unwrap() >= 10 * 60_000);
        // Only a holder of a list it opened, of that list's project.
        assert!(
            b.seal_host_command(
                &p.user,
                &laptop,
                &CommandRequest::Continue {
                    session: SESSION.into(),
                    project: "github.com/acme/other".into(),
                    via: None
                },
                now_ms()
            )
            .is_err()
        );
        assert!(
            b.seal_host_command(
                &p.user,
                &laptop,
                &CommandRequest::Continue {
                    session: "0190f3c2-0000-7000-8000-0000000000ff".into(),
                    project: PROJECT.into(),
                    via: None
                },
                now_ms()
            )
            .is_err()
        );
        let post = ask(&mut b).unwrap();
        let body: Value = serde_json::from_str(post.request.body.as_deref().unwrap()).unwrap();
        let sealed = unhex(body["command"]["sealed"].as_str().unwrap()).unwrap();
        let browser = gruntas_client::e2e::DeviceId::parse(
            serde_json::to_value(b.state().unwrap()).unwrap()["device"]["id"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let opened = host_command::open_command(
            &sealed,
            &post.command_id,
            &browser,
            &p.laptop.device.id(),
            &p.keys,
            &p.chain,
            gruntas_client::remote::Remote::Full,
        )
        .unwrap()
        .unwrap();
        match opened {
            HostCommand::Take {
                session_id,
                cwd,
                origin,
                from_log,
            } => {
                assert_eq!(
                    (session_id.as_str(), cwd.as_str(), from_log.as_deref()),
                    (SESSION, "", Some(PROJECT))
                );
                assert_eq!(origin.map(|o| o.kind), Some(OriginKind::Person));
            }
            other => panic!("a take from the log, not {other:?}"),
        }

        // The laptop takes the session up: its record's next version, and
        // its head naming it. The list is not written.
        p.host(
            &p.laptop,
            2,
            Some(&s1),
            1,
            None,
            TaskState::Working,
            Hint::None,
        );
        let view = catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        let l = &view["lists"][0];
        assert_eq!(
            (
                l["holderName"].as_str(),
                l["holderOnline"].as_bool(),
                l["continueOffered"].as_bool()
            ),
            (Some("laptop"), Some(true), Some(false))
        );
        let held = p
            .desk
            .client(&p.url)
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        assert_eq!(
            held.records
                .iter()
                .find(|r| r.kind == WireKind::List)
                .map(|r| r.version),
            Some(1),
            "the list follows without a write"
        );
    }
}

/// CS10 — Integrate against a hostile registry. The stand-in misbehaves
/// on purpose (`POST /_state_store/hostile`): it serves a record's older
/// write again (a rollback), lets two writers win one version (a fork),
/// copies a record under another id or brings back a removed one (a
/// replay), and holds a device's records of a kind back from every feed
/// (withheld, then late). Each case is refused or shown for what it is,
/// never applied wrong (central state D1, D7, D8, D11–D13, D23).
///
/// The two-daemon cases the testing decisions name are each ticket's own:
/// a handoff without a list write and a stale holder (`cs04`), two creates
/// racing (`cs04`), an offline outbox merging (`cs05`), a person's answer
/// replacing an agent's (`cs06`).
mod cs10 {
    use super::cs03;
    use gruntas_api::Client;
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::lists::{Choice, Decision, DecisionState, LocalCall, NewTask, Refusal};
    use gruntas_client::protocol::{Activity, OriginKind};
    use gruntas_client::status::TaskState;
    use gruntas_client::store::fold::Progress;
    use gruntas_client::store::head::{Head, HeadEntry, seal_head};
    use gruntas_client::store::intent::IntentOrigin;
    use gruntas_client::store::{Kind, Writer};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::daemon::lists::{Asker, Caller, take};
    use gruntas_harness::sync::answers::{self, Answering, Holder, Status};
    use gruntas_harness::sync::shared_lists::{Keys, Shared};
    use std::collections::HashSet;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;

    const TOKEN: &str = "krowk_sk_cs10";
    const T0: u64 = 1_790_000_000;
    const PROJECT: &str = "github.com/Acme/App";
    const KEY: &str = "integration/central-state";
    /// The holder session on the desk, which asks the decisions.
    const HOLDER: &str = "0190f3c2-0000-7000-8000-0000000000a1";
    /// An agent on the laptop, started by no one here.
    const AGENT: &str = "0190f3c2-0000-7000-8000-0000000000b1";

    /// One HTTP request to the stand-in at `base` (a client's `…/v1`),
    /// its body as JSON.
    fn raw(base: &str, line: &str) -> serde_json::Value {
        let addr = base.trim_start_matches("http://").trim_end_matches("/v1");
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(
            conn,
            "{line} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"), "{answer}");
        serde_json::from_str(body).unwrap()
    }

    /// The stand-in at `base` told to misbehave: `act` and its query.
    fn hostile(base: &str, act: &str) {
        raw(base, &format!("POST /_state_store/hostile?act={act}"));
    }

    /// The id of the record of `kind` the stand-in holds, written (or
    /// removed) last by `device` when named.
    fn stored_id(base: &str, kind: &str, device: Option<&str>) -> String {
        let all = raw(base, "GET /_state_store");
        let rows: Vec<&serde_json::Value> = all["records"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| {
                r["kind"] == kind
                    && device.is_none_or(|d| r["device"].as_str().unwrap().eq_ignore_ascii_case(d))
            })
            .collect();
        assert_eq!(rows.len(), 1, "one {kind} record of {device:?}: {all}");
        rows[0]["id"].as_str().unwrap().to_string()
    }

    /// D7, D23: a session record the registry rolls back to a version
    /// below the one this reader pinned is refused; the reader keeps
    /// showing the last good one, and says so.
    #[test]
    fn cs10_a_rolled_back_session_record_keeps_the_last_good_one_and_says_so() {
        let mut p = cs03::person("cs10-rollback");
        let base = p.alpha.a.api.base_url.clone();
        hostile(&base, "record");
        p.bravo.announce(true);
        for state in [TaskState::Working, TaskState::InputRequired] {
            p.alpha.announce(true);
            p.alpha.publisher.refreshed();
            let board = p.alpha.board(vec![cs03::task("a-1", state)]);
            // Past the session's 5 s coalescing each time.
            p.alpha
                .publisher
                .publish(
                    &board,
                    &p.alpha.a,
                    std::time::Instant::now()
                        + std::time::Duration::from_secs(if state == TaskState::Working {
                            0
                        } else {
                            6
                        }),
                )
                .unwrap();
        }
        let state = |r: &gruntas_harness::sync::status_store::Reading| {
            cs03::machine(r, &p.alpha)
                .board
                .as_ref()
                .unwrap()
                .tasks
                .iter()
                .map(|t| t.status.state)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            state(&p.bravo.read_from(&p.cache, None)),
            [TaskState::InputRequired],
            "bravo pinned version 2"
        );

        // The registry serves version 1 again, as the latest.
        let id = stored_id(&base, "session", Some(&p.alpha.a.device.to_string()));
        hostile(&base, &format!("serve&id={id}&index=0"));
        let reading = p.bravo.read_from(&p.cache, None);
        assert_eq!(
            state(&reading),
            [TaskState::InputRequired],
            "the last good version, never the rolled back one: {reading:?}"
        );
        let a = cs03::machine(&reading, &p.alpha);
        assert!(
            a.reports.iter().any(|r| r.contains("refused")
                && r.contains("version 1 of a record this device has seen at version 2")),
            "said so: {:?}",
            a.reports
        );
    }

    struct Machine {
        device: DeviceKey,
        signing: [u8; 32],
        key: String,
        dir: PathBuf,
        /// Its head's version and bytes, as its daemon keeps them.
        head: std::sync::Mutex<(u64, Option<Vec<u8>>)>,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            let dir = std::env::temp_dir().join(format!(
                "gruntas-cs10-{name}-{}-{}",
                std::process::id(),
                gruntas_store::new_id()
            ));
            std::fs::create_dir_all(dir.join("home/sessions")).unwrap();
            Machine {
                device: DeviceKey::generate(),
                signing: *SigningKey::generate().secret_bytes(),
                key: format!("{TOKEN}#{name}"),
                dir,
                head: Default::default(),
            }
        }

        fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing).unwrap()
        }

        fn subject(&self, name: &str, kind: DeviceKind) -> Subject {
            Subject {
                kind,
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

    impl Drop for Machine {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The person: the desk hosting the holder session, which asked a
    /// decision on its list; the laptop, another machine of theirs; the
    /// phone, a browser whose approval key the desk pinned. The stand-in
    /// keeps every write, to misbehave with.
    struct Person {
        _registry: gruntas_devregistry::Running,
        url: String,
        desk: Machine,
        laptop: Machine,
        phone: Machine,
        chain: Chain,
        user: UserKey,
        approval: SigningKey,
        decision: String,
    }

    fn now() -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    fn person() -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop, phone) = (
            Machine::new("desk"),
            Machine::new("laptop"),
            Machine::new("phone"),
        );
        let (chain, start) = Chain::start(
            desk.subject("desk", DeviceKind::Device),
            &desk.signing(),
            None,
            T0,
        )
        .unwrap();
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
                desk.device.id().to_string(),
                hex(&user.wrap_to(&desk.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).init_device_list(&init).unwrap();
        let added = vec![
            Change::Add(laptop.subject("laptop", DeviceKind::Device)),
            Change::Add(phone.subject("phone", DeviceKind::Browser)),
        ];
        let (chain, added) = chain
            .batch(&user, added, desk.device.id(), &desk.signing(), T0 + 1)
            .unwrap();
        let wraps = [&laptop, &phone]
            .iter()
            .map(|m| {
                (
                    m.device.id().to_string(),
                    hex(&user.wrap_to(&m.device.public()).unwrap()),
                )
            })
            .collect();
        desk.client(&url)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps,
                start_over: false,
            })
            .unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        phone.client(&url).claim_key_device().unwrap();
        let mut p = Person {
            _registry: registry,
            url,
            desk,
            laptop,
            phone,
            chain,
            user: added.newest,
            approval: SigningKey::generate(),
            decision: String::new(),
        };
        p.config(&p.desk);
        // Every write kept from the first, to serve again.
        hostile(&p.url, "record");
        let desk = p.shared(&p.desk);
        p.head(&p.desk, &desk, &[HOLDER], now());
        let list = Activity::List {
            session_id: HOLDER.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![task("a")],
            state: None,
            pr: None,
        };
        take(&p.desk.dir, &list, &me(HOLDER), Some(&desk), now()).unwrap();
        p.decision = p.ask(&desk, "Which store?");
        p
    }

    fn task(id: &str) -> NewTask {
        NewTask {
            id: id.into(),
            title: id.into(),
            ..NewTask::default()
        }
    }

    /// `session` asking on its own machine, which has it.
    fn me(session: &str) -> Asker {
        Asker {
            caller: Caller {
                session: session.into(),
                ..Caller::default()
            },
            project: PROJECT.into(),
            adopts: None,
            here: HashSet::from([session.to_string()]),
            hosted: HashSet::from([session.to_string()]),
        }
    }

    impl Person {
        fn shared(&self, m: &Machine) -> Shared {
            Shared::connect(Keys {
                api: Arc::new(m.client(&self.url)),
                device: m.device.id(),
                signing: m.signing(),
                keys: UserKeys::new(self.user.clone(), []).unwrap(),
                chain: self.chain.clone(),
            })
            .unwrap()
        }

        /// `m`'s config: `decide` attended, the phone's approval key pinned.
        fn config(&self, m: &Machine) {
            let pin = serde_json::json!({ "device": self.phone.device.id().to_string(), "fingerprint": gruntas_client::approval::fingerprint(&self.approval.public().0) });
            let config = serde_json::json!({ "decide": "attended", "steer": "attended", gruntas_client::approval::PINS_KEY: [pin] });
            std::fs::write(
                m.dir.join("home").join(gruntas_api::home::CONFIG),
                config.to_string(),
            )
            .unwrap();
        }

        /// `m`'s daemon publishes its head at `at`, naming `sessions` (D8).
        fn head(&self, m: &Machine, shared: &Shared, sessions: &[&str], at: jiff::Timestamp) {
            let keys = UserKeys::new(self.user.clone(), []).unwrap();
            let signing = m.signing();
            let writer = Writer {
                device: m.device.id(),
                signing: &signing,
                keys: &keys,
                current_generation: self.chain.generation(),
            };
            let records = sessions
                .iter()
                .map(|s| HeadEntry {
                    id: shared.ids().session(s).to_string(),
                    kind: Kind::Session,
                    version: 1,
                })
                .collect();
            let head = Head {
                device: m.device.id().to_string(),
                published_at: at.to_string(),
                records,
            };
            let mut held = m.head.lock().unwrap();
            let replaces = held.0;
            let (id, sealed) = seal_head(
                &head,
                replaces + 1,
                held.1.as_deref(),
                shared.ids(),
                &writer,
            )
            .unwrap();
            m.client(&self.url)
                .put_state_record(&Put {
                    id: &id.to_string(),
                    kind: WireKind::Head,
                    version: replaces + 1,
                    replaces,
                    hint: Hint::None,
                    sealed: &sealed.bytes,
                })
                .unwrap();
            *held = (replaces + 1, Some(sealed.bytes));
        }

        /// The holder asks `question` on its list, options a and b; the
        /// decision's id.
        fn ask(&self, desk: &Shared, question: &str) -> String {
            let ask = LocalCall::Ask { session: HOLDER.into(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": gruntas_store::new_id(), "question": question, "options": ["json", "sqlite"], "reversible": true })).unwrap()) };
            let caller = Caller {
                session: HOLDER.into(),
                ..Caller::default()
            };
            let reply = gruntas_harness::sync::shared_lists::update(
                &self.desk.dir,
                now(),
                Some(desk),
                Some(PROJECT),
                |st, _| {
                    gruntas_harness::daemon::lists::local(
                        st,
                        &ask,
                        &caller,
                        Some(PROJECT),
                        now(),
                        gruntas_store::new_id,
                    )
                },
            )
            .unwrap()
            .unwrap();
            reply.decision.unwrap().id
        }

        /// One pass of the desk's ruler, its daemon having the holder.
        fn rule(&self) -> Vec<String> {
            let sessions = self.desk.dir.join("home/sessions");
            answers::rule(
                &Holder {
                    dir: &self.desk.dir,
                    sessions: &sessions,
                    here: &|s| s == HOLDER,
                    hosted: &|s| s == HOLDER,
                },
                &self.shared(&self.desk),
                now(),
            )
            .unwrap()
        }

        /// `decision` as the store holds it, read from the laptop.
        fn read(&self, decision: &str) -> Decision {
            answers::find(&self.shared(&self.laptop), decision)
                .unwrap()
                .unwrap()
                .1
        }

        fn status(&self, answer: &str) -> Status {
            answers::status(&self.shared(&self.laptop), answer, now())
                .unwrap()
                .unwrap()
        }

        /// An agent's answer to `decision` from the laptop.
        fn agent(&self, decision: &str, choice: Choice) -> Status {
            let origin = IntentOrigin {
                kind: OriginKind::Agent,
                session: Some(AGENT.into()),
                attended: true,
                via: None,
                role: None,
                ancestry: Vec::new(),
            };
            answers::send(
                &self.shared(&self.laptop),
                &Answering {
                    decision: decision.into(),
                    choice,
                    origin,
                    verified: false,
                },
                None,
                now(),
            )
            .unwrap()
            .unwrap()
        }

        /// The person's answer to `decision` from the phone, signed by its
        /// approval key.
        fn phone(&self, decision: &str, choice: Choice) -> Status {
            let origin = IntentOrigin {
                kind: OriginKind::Person,
                session: None,
                attended: true,
                via: Some("inbox".into()),
                role: None,
                ancestry: Vec::new(),
            };
            answers::send(
                &self.shared(&self.phone),
                &Answering {
                    decision: decision.into(),
                    choice,
                    origin,
                    verified: false,
                },
                Some(&self.approval),
                now(),
            )
            .unwrap()
            .unwrap()
        }

        /// The list's record id, as the stand-in holds it.
        fn list_id(&self) -> String {
            let desk = self.shared(&self.desk);
            desk.ids()
                .list(&desk.ids().canonical_project(PROJECT), KEY)
                .to_string()
        }

        /// The list as the third reader `shared` reads it: its version and
        /// tasks' ids, or the refusal.
        fn list_on(&self, shared: &Shared) -> Result<Option<(u64, Vec<String>)>, String> {
            shared.list(PROJECT, KEY).map(|h| {
                h.map(|h| {
                    (
                        h.version,
                        h.record.list.tasks.iter().map(|t| t.id.clone()).collect(),
                    )
                })
            })
        }
    }

    fn a() -> Choice {
        Choice::Option("a".into())
    }

    fn b() -> Choice {
        Choice::Option("b".into())
    }

    /// D7, D23: a list the registry rolls back below a version a device
    /// pinned is refused there; the holder's daemon writes nothing over it
    /// and keeps its own copy, so the list is stuck, never wrong; served
    /// honestly again, it moves on from the last good version.
    #[test]
    fn cs10_a_rolled_back_list_is_refused_and_never_written_over() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let add = |t: &str| Activity::List {
            session_id: HOLDER.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![task(t)],
            state: None,
            pr: None,
        };
        take(&p.desk.dir, &add("b"), &me(HOLDER), Some(&desk), now()).unwrap();
        let (v, _) = p.list_on(&laptop).unwrap().unwrap();
        assert_eq!(v, 3, "made, asked, b added");

        // The registry serves the list as it was made (version 1).
        let id = p.list_id();
        hostile(&p.url, &format!("serve&id={id}&index=0"));
        for reader in [&laptop, &desk] {
            let e = p.list_on(reader).unwrap_err();
            assert!(
                e.contains("version 1 of a record this device has seen at version 3"),
                "{e}"
            );
        }
        // A fresh reader has no pin: shown an older, authentic version (D23).
        assert_eq!(
            p.list_on(&p.shared(&p.laptop)).unwrap().map(|l| l.0),
            Some(1)
        );
        // The holder's next change is refused, said so; lists.json keeps
        // the last good version.
        let e = take(&p.desk.dir, &add("c"), &me(HOLDER), Some(&desk), now()).unwrap_err();
        assert!(
            e.to_string().contains("is refused")
                && e.to_string()
                    .contains("version 1 of a record this device has seen at version 3"),
            "{e}"
        );
        let kept = gruntas_harness::daemon::lists::Store::read(&p.desk.dir, now()).unwrap();
        assert!(
            kept.decision(&p.decision).is_some(),
            "lists.json still holds what the rollback hid"
        );

        // Served honestly again: the change lands on the last good version.
        hostile(&p.url, &format!("serve&id={id}&index=2"));
        take(&p.desk.dir, &add("c"), &me(HOLDER), Some(&desk), now()).unwrap();
        assert_eq!(
            p.list_on(&laptop).unwrap().unwrap(),
            (4, vec!["a".to_string(), "b".into(), "c".into()])
        );
        assert_eq!(
            p.read(&p.decision).state,
            DecisionState::Open,
            "the decision the rollback hid is still there"
        );
    }

    /// D7, D23: a fork — the registry hides the holder's latest version
    /// from another machine, which then writes its own at that version —
    /// is refused by every reader that pinned the other side, the holder's
    /// included; neither side is taken for the other.
    #[test]
    fn cs10_a_forked_list_is_refused_by_every_reader_that_pinned_the_other_side() {
        let p = person();
        let (desk, third) = (p.shared(&p.desk), p.shared(&p.phone));
        assert_eq!(p.list_on(&third).unwrap().unwrap().0, 2);
        assert_eq!(p.list_on(&desk).unwrap().unwrap().0, 2);
        // Hidden: the laptop is shown the list as made, before the
        // decision; a session continuing the holder takes it over there.
        let id = p.list_id();
        hostile(&p.url, &format!("serve&id={id}&index=0"));
        let rolled = Asker {
            caller: Caller {
                session: AGENT.into(),
                started_by: None,
                continues: Some(HOLDER.into()),
            },
            project: PROJECT.into(),
            adopts: None,
            here: HashSet::from([AGENT.to_string()]),
            hosted: HashSet::from([AGENT.to_string()]),
        };
        let over = Activity::List {
            session_id: AGENT.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![task("c")],
            state: None,
            pr: None,
        };
        take(
            &p.laptop.dir,
            &over,
            &rolled,
            Some(&p.shared(&p.laptop)),
            now(),
        )
        .unwrap();
        for reader in [&third, &desk] {
            let e = p.list_on(reader).unwrap_err();
            assert!(e.contains("conflicting version 2"), "{e}");
        }
        // The holder's daemon writes nothing over it: its decision stays
        // in its own copy, never lost to the fork.
        let e = take(
            &p.desk.dir,
            &Activity::ListTask {
                session_id: HOLDER.into(),
                key: KEY.into(),
                task: "a".into(),
                state: Some(gruntas_client::lists::ListTaskState::Done),
                pr: None,
                note: None,
                evidence: None,
            },
            &me(HOLDER),
            Some(&desk),
            now(),
        )
        .unwrap_err();
        assert!(e.to_string().contains("conflicting version 2"), "{e}");
        assert!(
            gruntas_harness::daemon::lists::Store::read(&p.desk.dir, now())
                .unwrap()
                .decision(&p.decision)
                .is_some()
        );
        // And no answer is applied to either side.
        assert!(p.rule().is_empty());
    }

    /// D12, D23: the registry holds the person's answer back until an
    /// agent's was accepted and applied, then lets it through: late, it is
    /// refused as already applied, and the agent's answer stands.
    #[test]
    fn cs10_a_persons_answer_held_back_past_an_agents_apply_is_refused_already_applied() {
        let p = person();
        hostile(
            &p.url,
            &format!("withhold&device={}&kind=answer", p.phone.device.id()),
        );
        let late = p.phone(&p.decision, a());
        let agents = p.agent(&p.decision, b());
        assert_eq!(p.rule(), vec![p.decision.clone()]);
        assert_eq!(
            p.read(&p.decision).answer.map(|a| (a.choice, a.by.kind)),
            Some((b(), OriginKind::Agent))
        );

        hostile(&p.url, "release");
        assert!(p.rule().is_empty(), "nothing applied again");
        let d = p.read(&p.decision);
        assert_eq!(
            (d.state, d.answer.map(|a| a.choice)),
            (DecisionState::Answered, Some(b()))
        );
        let st = p.status(&late.answer);
        assert!(
            matches!(&st.progress, Progress::Refused { code, .. } if code == "already_applied"),
            "{st:?}"
        );
        assert!(matches!(
            p.status(&agents.answer).progress,
            Progress::Accepted { applied: true, .. }
        ));
    }

    /// D11, D23: an intent the registry replays — brought back after its
    /// decision closed and its record was removed, or copied under another
    /// id — answers nothing again, nor the next decision asked.
    #[test]
    fn cs10_a_replayed_intent_answers_nothing_again_nor_another_decision() {
        let p = person();
        p.phone(&p.decision, a());
        assert_eq!(p.rule(), vec![p.decision.clone()]);
        // The holder session marks it applied; the next pass removes the
        // intent of the decision now closed.
        let desk = p.shared(&p.desk);
        let resolve = LocalCall::Resolve {
            session: HOLDER.into(),
            decision: p.decision.clone(),
            outcome: gruntas_client::lists::Resolution::Applied,
            asked_again: None,
        };
        let caller = Caller {
            session: HOLDER.into(),
            ..Caller::default()
        };
        gruntas_harness::sync::shared_lists::update(
            &p.desk.dir,
            now(),
            Some(&desk),
            Some(PROJECT),
            |st, _| {
                gruntas_harness::daemon::lists::local(
                    st,
                    &resolve,
                    &caller,
                    Some(PROJECT),
                    now(),
                    gruntas_store::new_id,
                )
            },
        )
        .unwrap()
        .unwrap();
        let next = p.ask(&desk, "Which store?");
        assert!(p.rule().is_empty());
        let answer_id = stored_id(&p.url, "answer", None);
        let gone = raw(&p.url, "GET /_state_store");
        assert!(
            gone["records"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == answer_id.as_str() && r["removed"] == true),
            "removed once its decision closed: {gone}"
        );

        let copy = "ab".repeat(32);
        hostile(&p.url, &format!("serve&id={answer_id}&index=0"));
        hostile(&p.url, &format!("serve&id={answer_id}&index=0&as={copy}"));
        let served = raw(&p.url, "GET /_state_store");
        for id in [&answer_id, &copy] {
            assert!(
                served["records"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["id"] == id.as_str()
                        && r["kind"] == "answer"
                        && r["removed"] == false),
                "{id} served live: {served}"
            );
        }
        // The copy does not open under the id it is served as; the replay
        // under its own still names the decision it answered.
        let laptop = p.shared(&p.laptop);
        let list = answers::find(&laptop, &next).unwrap().unwrap().0.id;
        let opened: Vec<String> = laptop
            .answers(&list)
            .unwrap()
            .iter()
            .map(|a| a.id.to_string())
            .collect();
        assert_eq!(
            opened,
            std::slice::from_ref(&answer_id),
            "the copy is refused"
        );
        assert!(p.rule().is_empty(), "nothing applied");
        assert_eq!(p.read(&next).state, DecisionState::Open);
        let d = p.read(&p.decision);
        assert_eq!(
            (d.state, d.answer.map(|a| a.choice)),
            (DecisionState::Applied, Some(a()))
        );
        assert!(
            p.read(&next).answer.is_none()
                && answers::find(&p.shared(&p.laptop), &next)
                    .unwrap()
                    .unwrap()
                    .0
                    .record
                    .rulings
                    .iter()
                    .all(|r| r.decision != next),
            "no ruling on the next decision"
        );
    }

    /// D8, D16, D23: a registry withholding a live holder's head makes its
    /// list claimable by another machine's session (accepted); the
    /// holder's next change then says it no longer holds the list, never
    /// writing over the claim.
    #[test]
    fn cs10_a_withheld_head_makes_a_live_holders_list_claimable_and_the_holder_is_told() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let stranger = "0190f3c2-0000-7000-8000-0000000000c1";
        let claim = Activity::List {
            session_id: stranger.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![task("s")],
            state: None,
            pr: None,
        };
        p.head(&p.laptop, &laptop, &[stranger], now());
        assert_eq!(
            take(&p.laptop.dir, &claim, &me(stranger), Some(&laptop), now()).unwrap_err(),
            Refusal::LiveHolder {
                holder: HOLDER.into()
            }
        );

        hostile(
            &p.url,
            &format!("withhold&device={}&kind=head", p.desk.device.id()),
        );
        let (l, _) = take(
            &p.laptop.dir,
            &claim,
            &me(stranger),
            Some(&p.shared(&p.laptop)),
            now(),
        )
        .unwrap();
        assert_eq!(l.holder.session, stranger, "claimed: the accepted risk");
        let e = take(
            &p.desk.dir,
            &Activity::ListTask {
                session_id: HOLDER.into(),
                key: KEY.into(),
                task: "a".into(),
                state: Some(gruntas_client::lists::ListTaskState::Done),
                pr: None,
                note: None,
                evidence: None,
            },
            &me(HOLDER),
            Some(&desk),
            now(),
        )
        .unwrap_err();
        assert_eq!(
            e,
            Refusal::NotHolder {
                holder: stranger.into()
            },
            "the holder is told"
        );
        assert_eq!(
            p.list_on(&p.shared(&p.phone)).unwrap().map(|l| l.1),
            Some(vec!["a".to_string(), "s".into()])
        );
    }

    /// D12, D19, D22 end to end: the person answers from the inbox (the
    /// browser module, signing with its approval key); the desk's daemon,
    /// hosting the holder, rules and applies it; the inbox then reads
    /// `Accepted by desk`, and the desk was sent no `decide` command.
    #[test]
    fn cs10_an_inbox_answer_reaches_accepted_by_the_holders_machine_with_no_decide_command() {
        use super::cs09;
        let (p, mut b) = cs09::person();
        let desk_machine = Machine::new("e2e-desk");
        let desk_dir = desk_machine.dir.clone();
        let desk = Shared::connect(Keys {
            api: Arc::new(p.desk.client(&p.url)),
            device: p.desk.device.id(),
            signing: SigningKey::from_secret(&p.desk.signing.secret_bytes()[..]).unwrap(),
            keys: UserKeys::new(p.keys.newest().clone(), []).unwrap(),
            chain: p.chain.clone(),
        })
        .unwrap();
        // The desk pinned the browser's approval key, on a terminal.
        let browser = p
            .chain
            .devices()
            .iter()
            .find(|d| d.kind == DeviceKind::Browser)
            .unwrap()
            .id();
        let approval = SigningKey::from_secret(&cs09::SEED).unwrap().public();
        let pin = serde_json::json!({ "device": browser.to_string(), "fingerprint": gruntas_client::approval::fingerprint(&approval.0) });
        std::fs::write(
            desk_dir.join("home").join(gruntas_api::home::CONFIG),
            serde_json::json!({ "decide": "attended", gruntas_client::approval::PINS_KEY: [pin] })
                .to_string(),
        )
        .unwrap();

        // The holder's list and its question, as the desk's daemon writes them.
        let list = Activity::List {
            session_id: HOLDER.into(),
            key: KEY.into(),
            title: "Train".into(),
            reference: None,
            tasks: vec![task("a")],
            state: None,
            pr: None,
        };
        take(&desk_dir, &list, &me(HOLDER), Some(&desk), now()).unwrap();
        let ask = LocalCall::Ask { session: HOLDER.into(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "store", "question": "Which store?", "options": ["json", "sqlite"], "reversible": true })).unwrap()) };
        let caller = Caller {
            session: HOLDER.into(),
            ..Caller::default()
        };
        let decision = gruntas_harness::sync::shared_lists::update(
            &desk_dir,
            now(),
            Some(&desk),
            Some(PROJECT),
            |st, _| {
                gruntas_harness::daemon::lists::local(
                    st,
                    &ask,
                    &caller,
                    Some(PROJECT),
                    now(),
                    gruntas_store::new_id,
                )
            },
        )
        .unwrap()
        .unwrap()
        .decision
        .unwrap()
        .id;
        let keys = UserKeys::new(p.keys.newest().clone(), []).unwrap();
        let writer = Writer {
            device: p.desk.device.id(),
            signing: &p.desk.signing,
            keys: &keys,
            current_generation: p.chain.generation(),
        };
        // Its session record and head, as its publisher writes them.
        let task = gruntas_client::status::Task {
            id: HOLDER.into(),
            status: gruntas_client::status::TaskStatus {
                state: TaskState::InputRequired,
                message: None,
                timestamp: now().to_string(),
            },
            history: Vec::new(),
            metadata: Default::default(),
        };
        let record = gruntas_client::store::session::SessionRecord {
            device: p.desk.device.id().to_string(),
            published_at: now().to_string(),
            task,
        };
        let (sid, sealed) =
            gruntas_client::store::session::seal_session(&record, 1, None, desk.ids(), &writer)
                .unwrap();
        p.desk
            .client(&p.url)
            .put_state_record(&Put {
                id: &sid.to_string(),
                kind: WireKind::Session,
                version: 1,
                replaces: 0,
                hint: Hint::NeedsYou,
                sealed: &sealed.bytes,
            })
            .unwrap();
        let head = Head {
            device: p.desk.device.id().to_string(),
            published_at: now().to_string(),
            records: vec![HeadEntry {
                id: sid.to_string(),
                kind: Kind::Session,
                version: 1,
            }],
        };
        let (hid, sealed) = seal_head(&head, 1, None, desk.ids(), &writer).unwrap();
        p.desk
            .client(&p.url)
            .put_state_record(&Put {
                id: &hid.to_string(),
                kind: WireKind::Head,
                version: 1,
                replaces: 0,
                hint: Hint::None,
                sealed: &sealed.bytes,
            })
            .unwrap();

        // The inbox: its keys, its approval key in the person's record, the
        // store from the feed, and the person's answer.
        b.store_open(&p.user, None, cs09::now_ms()).unwrap();
        cs09::keyed(&p, &mut b);
        let view = cs09::catch_up(&p, &mut b, 0);
        let put = b
            .approval_key_put(&p.user, &cs09::SEED, None, cs09::now_ms())
            .unwrap();
        assert_eq!(cs09::send(&p, &put.request).0, 200);
        let held = cs09::get(
            &p,
            &mut b,
            &format!("/v1/users/{}/records/approvalKeys", p.user),
        );
        b.store_keys(
            None,
            Some((
                &gruntas_client::e2e::unhex(held["record"]["sealed"].as_str().unwrap()).unwrap(),
                held["record"]["revision"].as_u64().unwrap(),
            )),
            cs09::now_ms(),
        )
        .unwrap();
        let list_id = desk
            .ids()
            .list(&desk.ids().canonical_project(PROJECT), KEY)
            .to_string();
        let answer = b
            .store_answer(
                &p.user,
                &list_id,
                &decision,
                &Choice::Option("b".into()),
                Some(&cs09::SEED),
                Some("inbox".into()),
                cs09::now_ms(),
            )
            .unwrap();
        assert_eq!(cs09::send(&p, &answer.request).0, 200);
        let view = cs09::catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        assert_eq!(cs09::mine(&view), [("queued".to_string(), None)]);

        // One pass of the desk's ruler (its feed wakes it in the daemon),
        // which rules and applies.
        let sessions = desk_dir.join("home/sessions");
        let applied = answers::rule(
            &Holder {
                dir: &desk_dir,
                sessions: &sessions,
                here: &|s| s == HOLDER,
                hosted: &|s| s == HOLDER,
            },
            &desk,
            now(),
        )
        .unwrap();
        assert_eq!(applied, vec![decision.clone()]);
        let view = cs09::catch_up(&p, &mut b, view["cursor"].as_u64().unwrap());
        assert_eq!(
            cs09::mine(&view),
            [("accepted".to_string(), None)],
            "{view}"
        );
        assert_eq!(
            (
                view["lists"][0]["holderName"].as_str(),
                view["lists"][0]["holderOnline"].as_bool()
            ),
            (Some("desk"), Some(true)),
            "Accepted by desk: {view}"
        );
        let d = answers::find(&desk, &decision).unwrap().unwrap().1;
        assert_eq!(
            d.answer.map(|a| (a.choice, a.by.kind)),
            Some((Choice::Option("b".into()), OriginKind::Person))
        );
        let feed = p
            .desk
            .client(&p.url)
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        assert!(
            feed.commands.is_empty(),
            "no decide command: {:?}",
            feed.commands
        );
    }
}
