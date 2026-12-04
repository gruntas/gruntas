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
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::presence::{self, Announcement};
    use gruntas_client::status::{Board, Field, Health, Message, Task, TaskMetadata, TaskState, TaskStatus};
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
            Machine { device: DeviceKey::generate(), signing: SigningKey::generate(), key: format!("krowk_sk_cs03#{name}") }
        }

        fn subject(&self, name: &str) -> Subject {
            Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: self.device.public(), signing: self.signing.public() }
        }

        fn client(&self, url: &str) -> Client {
            let signing = SigningKey::from_secret(&self.signing.secret_bytes()[..]).unwrap();
            Client::new(url, &self.key).signed_by(DeviceSigner::new(self.device.id(), signing).shared())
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
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", registry.url());
        let (alpha, bravo) = (Machine::new("alpha"), Machine::new("bravo"));
        let (chain, start) = Chain::start(alpha.subject("alpha"), &alpha.signing, None, T0).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let init = ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(alpha.device.id().to_string(), hex(&start.newest.wrap_to(&alpha.device.public()).unwrap()))], start_over: false };
        alpha.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain.batch(&start.newest, vec![Change::Add(bravo.subject("bravo"))], alpha.device.id(), &alpha.signing, T0 + 1).unwrap();
        let append = ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(bravo.device.id().to_string(), hex(&added.newest.wrap_to(&bravo.device.public()).unwrap()))], start_over: false };
        alpha.client(&url).append_device_list(&append).unwrap();
        bravo.client(&url).claim_key_device().unwrap();
        let daemon = |m: &Machine, name: &'static str| Daemon {
            a: Announcer { api: Arc::new(m.client(&url)), keys: UserKeys::new(added.newest.clone(), []).unwrap(), chain: chain.clone(), device: m.device.id() },
            publisher: Publisher::signed_by(&m.signing),
            signing: SigningKey::from_secret(&m.signing.secret_bytes()[..]).unwrap(),
            name,
        };
        let cache = std::env::temp_dir().join(format!("gruntas-cs03-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).unwrap();
        Person { alpha: daemon(&alpha, "alpha"), bravo: daemon(&bravo, "bravo"), _registry: registry, cache }
    }

    impl Drop for Person {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.cache);
        }
    }

    pub(crate) fn task(id: &str, state: TaskState) -> Task {
        let now = jiff::Timestamp::now().to_string();
        let mut t = Task { id: id.into(), status: TaskStatus { state, message: Some(Message::text(format!("{id}-m"), format!("{id} at work"))), timestamp: now.clone() }, history: Vec::new(), metadata: TaskMetadata::default() };
        let g = &mut t.metadata.gruntas;
        g.health = Some(Field::harness(Health::Serving));
        g.project = Some(Field::harness("github.com/acme/app".into()));
        g.last_activity = Some(Field::harness(now));
        t
    }

    impl Daemon {
        pub(crate) fn board(&self, tasks: Vec<Task>) -> Board {
            Board { device: self.a.device.to_string(), published_at: jiff::Timestamp::now().to_string(), sessions: tasks.iter().map(|t| t.id.clone()).collect(), tasks, load_history: Vec::new() }
        }

        /// Its presence, naming the `state` capability or not.
        pub(crate) fn announce(&self, capable: bool) {
            let a = Announcement { device: self.a.device.to_string(), name: self.name.into(), os: "linux".into(), version: "dev".into(), online_since_ms: 0, instances: Vec::new(), directories: Vec::new(), sessions: Vec::new(), capacity: None, repositories: Vec::new(), accepting: false, not_accepting_reason: None, steer: None, form: None, assistant_record: 0, capabilities: if capable { vec![presence::STATE.into()] } else { Vec::new() } };
            let sealed = presence::seal(&a, &self.a.keys, self.a.chain.generation(), &self.a.device).unwrap();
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
        pub(crate) fn read_from(&self, cache: &std::path::Path, source: Option<&dyn Source>) -> Reading {
            let r = status_store::Reader { api: &self.a.api, keys: &self.a.keys, chain: &self.a.chain, cache: Some(&cache.join(format!("{}-{}", self.name, status_store::CACHE_FILE))) };
            match source {
                Some(s) => status_store::read_from(&r, s).unwrap(),
                None => status_store::read(&r).unwrap(),
            }
        }
    }

    pub(crate) fn machine<'a>(reading: &'a Reading, d: &Daemon) -> &'a Read {
        reading.machines.iter().find(|m| m.device == d.a.device.to_string()).unwrap_or_else(|| panic!("{} is not read: {reading:?}", d.name))
    }

    fn states(r: &Read) -> Vec<(String, TaskState)> {
        r.board.as_ref().unwrap().tasks.iter().map(|t| (t.id.clone(), t.status.state)).collect()
    }

    #[test]
    fn cs03_gruntas_status_on_either_of_two_daemons_shows_both_machines_sessions_without_a_host_command_or_board_fetch() {
        let mut p = person("both");
        p.alpha.publish(vec![task("a-1", TaskState::Working), task("a-2", TaskState::InputRequired)]);
        p.bravo.publish(vec![task("b-1", TaskState::Working)]);
        // Neither machine published a board, and nothing was asked of
        // either: what shows came from the store.
        for reader in [&p.alpha, &p.bravo] {
            let reading = reader.read_from(&p.cache, None);
            assert!(reading.notes.is_empty(), "{reading:?}");
            let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
            assert_eq!(states(a), [("a-1".to_string(), TaskState::Working), ("a-2".to_string(), TaskState::InputRequired)]);
            assert_eq!(states(b), [("b-1".to_string(), TaskState::Working)]);
            for m in [a, b] {
                assert!(m.live.as_ref().is_some_and(|l| l.fresh) && !m.needs_update && m.reports.is_empty(), "{m:?}");
            }
        }
        // Read again from the cache's cursor: the same, and nothing new.
        let again = p.bravo.read_from(&p.cache, None);
        assert_eq!(states(machine(&again, &p.alpha)).len(), 2);
        assert!(p.alpha.a.api.status_board(&p.alpha.a.device.to_string()).unwrap().is_none(), "no board was published or fetched");
    }

    #[test]
    fn cs03_a_status_change_reaches_the_other_machines_reader_within_5_s_plus_one_feed_round() {
        let mut p = person("change");
        p.alpha.publish(vec![task("a-1", TaskState::Working)]);
        assert_eq!(states(machine(&p.bravo.read_from(&p.cache, None), &p.alpha)), [("a-1".to_string(), TaskState::Working)]);
        // The session asks for input just after its last publish: within
        // the session's 5 s coalescing, so it goes once that passes.
        let changed = Instant::now();
        let board = p.alpha.board(vec![task("a-1", TaskState::InputRequired)]);
        let (mut publisher, a) = (std::mem::replace(&mut p.alpha.publisher, Publisher::new(None)), Announcer { api: p.alpha.a.api.clone(), keys: UserKeys::new(p.alpha.a.keys.newest().clone(), []).unwrap(), chain: p.alpha.a.chain.clone(), device: p.alpha.a.device });
        let ticking = std::thread::spawn(move || {
            // The daemon's tick, every `boards::POLL`.
            while changed.elapsed() < Duration::from_secs(9) {
                publisher.tick(&board, &a, Instant::now());
                std::thread::sleep(gruntas_harness::sync::boards::POLL);
            }
        });
        let seen = loop {
            let reading = p.bravo.read_from(&p.cache, None);
            if states(machine(&reading, &p.alpha)) == [("a-1".to_string(), TaskState::InputRequired)] {
                break changed.elapsed();
            }
            assert!(changed.elapsed() < Duration::from_secs(9), "the change never reached bravo: {reading:?}");
            std::thread::sleep(Duration::from_millis(100));
        };
        // 5 s of coalescing, one poll of the daemon, one feed round.
        assert!(seen <= Duration::from_secs(5) + gruntas_harness::sync::boards::POLL + Duration::from_secs(1), "seen after {seen:?}");
        ticking.join().unwrap();
    }

    #[test]
    fn cs03_a_stopped_daemons_sessions_show_last_known_age_health_unknown_never_working() {
        let mut p = person("stopped");
        p.alpha.publish(vec![task("a-1", TaskState::Working), task("a-2", TaskState::InputRequired)]);
        assert!(machine(&p.bravo.read_from(&p.cache, None), &p.alpha).live.as_ref().is_some_and(|l| l.fresh));
        // Stopped: its presence withdrawn (`host stop`), its records left.
        p.alpha.a.api.delete_presence().unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let a = machine(&reading, &p.alpha);
        let live = a.live.as_ref().unwrap();
        assert!(!live.fresh && live.head_received_at.is_some(), "last known, from its head: {a:?}");
        let tasks = &a.board.as_ref().unwrap().tasks;
        assert_eq!(tasks.len(), 2);
        for t in tasks {
            assert_ne!(t.status.state, TaskState::Working, "never working: {t:?}");
            assert_eq!(t.metadata.gruntas.health.as_ref().map(|h| h.value), Some(Health::Unknown));
        }
        assert_eq!(tasks[1].status.state, TaskState::InputRequired, "a state other than working is its last known");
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
            if let Some(i) = feed.records.iter().position(|r| r.kind == gruntas_api::state::Kind::Session && r.device.eq_ignore_ascii_case(&self.device)) {
                feed.records.remove(i);
            }
            Ok(feed)
        }
    }

    #[test]
    fn cs03_a_record_a_misbehaving_stand_in_withholds_is_caught_by_the_head_and_reported() {
        let mut p = person("withheld");
        p.alpha.publish(vec![task("a-1", TaskState::Working), task("a-2", TaskState::Working)]);
        p.bravo.announce(true);
        let hostile = Withholding { api: &p.bravo.a.api, device: p.alpha.a.device.to_string() };
        let reading = p.bravo.read_from(&p.cache, Some(&hostile));
        let a = machine(&reading, &p.alpha);
        assert_eq!(states(a).len(), 1, "one served, one withheld: {a:?}");
        assert!(a.reports.iter().any(|r| r.contains("withheld 1 of its records that its head names")), "{:?}", a.reports);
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
        gruntas_harness::sync::boards::publish(&board, &p.bravo.a, &gruntas_client::status::statistics_id()).unwrap();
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
        p.bravo.publish(vec![task("moving", TaskState::InputRequired)]);
        let reading = p.bravo.read_from(&p.cache, None);
        let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
        assert_eq!(states(b), [("moving".to_string(), TaskState::InputRequired)]);
        assert!(states(a).is_empty() && a.reports.is_empty(), "moved, not withheld: {a:?}");
        // alpha's board still lists it, changed, past its coalescing: its
        // write conflicts, and from then on it leaves the session alone.
        let later = Instant::now() + Duration::from_secs(6);
        let board = p.alpha.board(vec![stale]);
        let first = p.alpha.publisher.publish(&board, &p.alpha.a, later);
        assert_eq!(first.as_ref().map_err(|(code, _)| code.as_str()), Err(gruntas_api::state::CONFLICT), "{first:?}");
        p.alpha.publisher.publish(&board, &p.alpha.a, later + Duration::from_secs(6)).unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let (a, b) = (machine(&reading, &p.alpha), machine(&reading, &p.bravo));
        assert_eq!(states(b), [("moving".to_string(), TaskState::InputRequired)], "bravo's word stands");
        assert!(states(a).is_empty() && a.reports.is_empty() && b.reports.is_empty(), "{a:?} {b:?}");
        // alpha restarts, its board unchanged: it reads who wrote the
        // record from its signature, and leaves it to bravo.
        p.alpha.publisher = Publisher::signed_by(&p.alpha.signing);
        p.alpha.publisher.publish(&board, &p.alpha.a, Instant::now()).unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        assert_eq!(states(machine(&reading, &p.bravo)), [("moving".to_string(), TaskState::InputRequired)], "after a restart too");
        assert!(machine(&reading, &p.alpha).reports.is_empty(), "{reading:?}");
        // bravo restarts after the session finished there, before any of
        // its writes landed again: its Task changed after alpha's record,
        // so it writes the final state.
        let done = p.bravo.board(vec![task("moving", TaskState::Completed)]);
        p.bravo.publisher = Publisher::signed_by(&p.bravo.signing);
        p.bravo.publisher.publish(&done, &p.bravo.a, Instant::now()).unwrap();
        let reading = p.alpha.read_from(&p.cache, None);
        assert_eq!(states(machine(&reading, &p.bravo)), [("moving".to_string(), TaskState::Completed)]);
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
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
    use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::host_command::ListsQuery;
    use gruntas_client::lists::{ListState, ListTaskState, NewTask, Refusal};
    use gruntas_client::protocol::{Activity, Registration};
    use gruntas_client::store::head::{seal_head, Head, HeadEntry};
    use gruntas_client::store::{Kind, Writer};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::daemon::lists::{asker, take, Asker, Caller, Store};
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
            let dir = std::env::temp_dir().join(format!("gruntas-cs04-{name}-{}-{}", std::process::id(), gruntas_store::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            Machine { device: DeviceKey::generate(), signing: *SigningKey::generate().secret_bytes(), key: format!("{TOKEN}#{name}"), dir, head: AtomicU64::new(0), head_bytes: std::sync::Mutex::new(None) }
        }

        pub(super) fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing).unwrap()
        }

        fn subject(&self, name: &str) -> Subject {
            Subject { kind: DeviceKind::Device, name: name.into(), os: "linux".into(), device: self.device.public(), signing: self.signing().public() }
        }

        pub(super) fn client(&self, url: &str) -> Client {
            Client::new(url, &self.key).signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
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
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop, third) = (Machine::new("desk"), Machine::new("laptop"), Machine::new("third"));
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing(), None, T0).unwrap();
        let user = start.newest;
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let init = ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(desk.device.id().to_string(), hex(&user.wrap_to(&desk.device.public()).unwrap()))], start_over: false };
        desk.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain.batch(&user, vec![Change::Add(laptop.subject("laptop")), Change::Add(third.subject("third"))], desk.device.id(), &desk.signing(), T0 + 1).unwrap();
        let wraps = [&laptop, &third].iter().map(|m| (m.device.id().to_string(), hex(&user.wrap_to(&m.device.public()).unwrap()))).collect();
        desk.client(&url).append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps, start_over: false }).unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        third.client(&url).claim_key_device().unwrap();
        Person { _registry: registry, url, desk, laptop, third, chain, user: added.newest }
    }

    impl Person {
        /// `m`'s handle on the store, as its daemon connects it.
        pub(super) fn shared(&self, m: &Machine) -> Shared {
            Shared::connect(Keys { api: Arc::new(m.client(&self.url)), device: m.device.id(), signing: m.signing(), keys: UserKeys::new(self.user.clone(), []).unwrap(), chain: self.chain.clone() }).unwrap()
        }

        /// `m`'s daemon publishes its head at `at`, naming the session
        /// records of `sessions` (D8).
        pub(super) fn head(&self, m: &Machine, shared: &Shared, sessions: &[&str], at: jiff::Timestamp) {
            let keys = UserKeys::new(self.user.clone(), []).unwrap();
            let signing = m.signing();
            let writer = Writer { device: m.device.id(), signing: &signing, keys: &keys, current_generation: self.chain.generation() };
            let records = sessions.iter().map(|s| HeadEntry { id: shared.ids().session(s).to_string(), kind: Kind::Session, version: 1 }).collect();
            let head = Head { device: m.device.id().to_string(), published_at: at.to_string(), records };
            let replaces = m.head.load(Ordering::SeqCst);
            let mut bytes = m.head_bytes.lock().unwrap();
            let (id, sealed) = seal_head(&head, replaces + 1, bytes.as_deref(), shared.ids(), &writer).unwrap();
            m.client(&self.url).put_state_record(&Put { id: &id.to_string(), kind: WireKind::Head, version: replaces + 1, replaces, hint: Hint::None, sealed: &sealed.bytes }).unwrap();
            m.head.store(replaces + 1, Ordering::SeqCst);
            *bytes = Some(sealed.bytes);
        }

        /// The list `key`'s record as the third machine reads it: its
        /// version and holder, and its tasks' ids.
        pub(super) fn read(&self, key: &str) -> Option<(u64, String, Vec<String>)> {
            self.shared(&self.third).list(PROJECT, key).unwrap().map(|h| (h.version, h.record.list.holder.session, h.record.list.tasks.iter().map(|t| t.id.clone()).collect()))
        }
    }

    pub(super) fn session(n: u8) -> String {
        format!("0190f3c2-0000-7000-8000-0000000000{n:02x}")
    }

    pub(super) fn task(id: &str) -> NewTask {
        NewTask { id: id.into(), title: format!("task {id}"), ..NewTask::default() }
    }

    pub(super) fn list(session: &str, key: &str, tasks: Vec<NewTask>) -> Activity {
        Activity::List { session_id: session.into(), key: key.into(), title: format!("{key}, by {session}"), reference: None, tasks, state: None, pr: None }
    }

    /// A session of `project` on a machine whose daemon has `here`.
    pub(super) fn who(session: &str, here: &[&str]) -> Asker {
        Asker { caller: Caller { session: session.into(), ..Caller::default() }, project: PROJECT.into(), here: here.iter().map(|s| s.to_string()).collect::<HashSet<_>>(), hosted: here.iter().map(|s| s.to_string()).collect() }
    }

    pub(super) fn now() -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    /// Longer ago than the presence lapse and a clock's allowed skew.
    fn stale() -> jiff::Timestamp {
        now() - jiff::SignedDuration::from_secs(shared_lists::LAPSE.as_secs() as i64 + gruntas_client::store::fold::CLOCK_SKEW_SECONDS + 1)
    }

    /// R-CST-8, D5: a repository checked out over ssh on one machine and
    /// https on another is one project, so its key names one list record.
    #[test]
    fn cs04_one_repository_over_ssh_on_one_machine_and_https_on_another_names_one_list() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let registered = |m: &Machine, s: &str, remote: &str| {
            let r: Registration = serde_json::from_value(serde_json::json!({ "sessionId": s, "harness": "claude", "repository": remote })).unwrap();
            let mut registry = Registry::load(&m.dir);
            registry.apply(&Activity::Register(r));
            registry
        };
        let (a, b) = (session(1), session(2));
        let ssh = registered(&p.desk, &a, "git@github.com:Acme/App.git");
        let https = registered(&p.laptop, &b, "https://someone:secret@GitHub.com:443/Acme/App");
        let (ld, ll) = (list(&a, KEY, vec![task("a")]), list(&b, KEY, vec![task("b")]));
        take(&p.desk.dir, &ld, &asker(&ld, &ssh, &Tasks::default(), None).unwrap(), Some(&desk), now()).unwrap();
        // The desk's head no longer names its session: the laptop's session
        // takes the list up, never makes a second one.
        p.head(&p.desk, &desk, &[], now());
        let (l, _) = take(&p.laptop.dir, &ll, &asker(&ll, &https, &Tasks::default(), None).unwrap(), Some(&laptop), now()).unwrap();
        assert_eq!(l.project, PROJECT);
        let all = p.shared(&p.third).lists(None).unwrap();
        assert_eq!(all.len(), 1, "one list record: {all:?}");
        assert_eq!(p.read(KEY), Some((2, b.clone(), vec!["a".into(), "b".into()])));
        assert_eq!(all[0].id, desk.ids().list(&desk.ids().project("git@github.com:Acme/App.git").unwrap(), KEY));
        assert_eq!(desk.ids().project("git@github.com:Acme/App.git"), laptop.ids().project("https://GitHub.com/Acme/App"));
    }

    /// R-CST-9, D4: two machines creating one key at once race on version
    /// 0; the loser reads the winner's list and joins it, so one list holds
    /// both creates' tasks, merged by id, the winner holding it.
    #[test]
    fn cs04_two_machines_creating_one_key_at_once_leave_one_list_with_both_sets_of_tasks_merged_by_id() {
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
            let ta = s.spawn(|| take(&p.desk.dir, &list(&a, KEY, vec![task("a"), task("shared")]), &who(&a, &[&a]), Some(&desk), now()));
            let tb = s.spawn(|| take(&p.laptop.dir, &list(&b, KEY, vec![task("b"), task("shared")]), &who(&b, &[&b]), Some(&laptop), now()));
            (ta.join().unwrap(), tb.join().unwrap())
        });
        let (la, lb) = (done_a.unwrap().0, done_b.unwrap().0);
        assert_eq!(la.holder.session, lb.holder.session, "both answer the one list");
        let winner = la.holder.session.clone();
        let (version, holder, mut tasks) = p.read(KEY).unwrap();
        tasks.sort();
        assert_eq!((version, holder, tasks), (2, winner.clone(), vec!["a".to_string(), "b".into(), "shared".into()]));
        assert_eq!(p.shared(&p.third).lists(None).unwrap().len(), 1);
        // The winner's title stays.
        assert_eq!(la.title, format!("{KEY}, by {winner}"));
    }

    /// R-CST-10, D16: a handoff keeps the session id, so the take writes
    /// nothing; the daemon now hosting the holder writes the list as the
    /// holder's, and a stranger can't claim it while its head is fresh.
    #[test]
    fn cs04_a_session_taken_to_another_machine_keeps_its_list_and_the_take_writes_no_list_version() {
        let p = person();
        let (desk, laptop, third) = (p.shared(&p.desk), p.shared(&p.laptop), p.shared(&p.third));
        let s = session(1);
        p.head(&p.desk, &desk, &[&s], now());
        take(&p.desk.dir, &list(&s, KEY, vec![task("a"), task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));

        // The session moves: the desk lets it go, the laptop hosts it.
        p.head(&p.desk, &desk, &[], now());
        p.head(&p.laptop, &laptop, &[&s], now());
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1), "the take wrote no list version");

        let task_update = Activity::ListTask { session_id: s.clone(), key: KEY.into(), task: "a".into(), state: Some(ListTaskState::Done), pr: None, note: None, evidence: None };
        let (l, _) = take(&p.laptop.dir, &task_update, &who(&s, &[&s]), Some(&laptop), now()).unwrap();
        assert_eq!(l.holder.session, s, "it still holds its list");
        assert_eq!(p.read(KEY).map(|r| (r.0, r.1)), Some((2, s.clone())));
        // Live on the laptop, wherever the reader is.
        let stranger = session(9);
        let e = take(&p.third.dir, &list(&stranger, KEY, vec![]), &who(&stranger, &[&stranger]), Some(&third), now()).unwrap_err();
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
        take(&p.desk.dir, &list(&old, KEY, vec![task("a")]), &who(&old, &[&old]), Some(&desk), now()).unwrap();
        take(&p.desk.dir, &list(&old, KEY, vec![task("b")]), &who(&old, &[&old]), Some(&desk), now()).unwrap();
        assert_eq!(p.read(KEY).map(|r| r.0), Some(2));

        let rolled = Asker { caller: Caller { session: new.clone(), started_by: None, continues: Some(old.clone()) }, project: PROJECT.into(), here: HashSet::from([new.clone()]), hosted: HashSet::from([new.clone()]) };
        let (l, _) = take(&p.laptop.dir, &list(&new, KEY, vec![task("c")]), &rolled, Some(&laptop), now()).unwrap();
        assert_eq!(l.holder.session, new);
        assert_eq!(p.read(KEY), Some((3, new.clone(), vec!["a".into(), "b".into(), "c".into()])), "one write took it over");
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
        take(&p.desk.dir, &list(&holder, KEY, vec![task("a")]), &who(&holder, &[&holder]), Some(&desk), now()).unwrap();

        let claim = || take(&p.laptop.dir, &list(&stranger, KEY, vec![task("b")]), &who(&stranger, &[&stranger]), Some(&laptop), now());
        assert_eq!(claim().unwrap_err(), Refusal::LiveHolder { holder: holder.clone() });
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1), "a refused claim writes nothing");

        // The desk's last head is older than the lapse: its holder is gone.
        // (Signed long ago: the stand-in stored it just now.)
        p.head(&p.desk, &desk, &[&holder], stale());
        let (l, _) = claim().unwrap();
        assert_eq!(l.holder.session, stranger);
        assert_eq!(p.read(KEY), Some((2, stranger.clone(), vec!["a".into(), "b".into()])));
    }

    /// D16, until heads are published: with no head in the store, a holder
    /// of a list another machine wrote last is live there, so a stranger
    /// here can't claim it.
    #[test]
    fn cs04_without_any_head_a_list_another_machine_wrote_is_not_claimed() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (holder, stranger) = (session(1), session(2));
        take(&p.desk.dir, &list(&holder, KEY, vec![task("a")]), &who(&holder, &[&holder]), Some(&desk), now()).unwrap();
        let e = take(&p.laptop.dir, &list(&stranger, KEY, vec![task("b")]), &who(&stranger, &[&stranger]), Some(&laptop), now()).unwrap_err();
        assert_eq!(e, Refusal::LiveHolder { holder: holder.clone() });
        assert!(Store::read(&p.laptop.dir, now()).unwrap().list(PROJECT, KEY).is_none_or(|l| l.tasks.len() == 1), "the refused claim kept nothing");
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));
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
        take(&p.desk.dir, &list(&s, KEY, vec![task("a"), task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        let ask = gruntas_client::lists::LocalCall::Ask { session: s.clone(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap()) };
        let caller = Caller { session: s.clone(), ..Caller::default() };
        shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| gruntas_harness::daemon::lists::local(st, &ask, &caller, Some(PROJECT), now(), gruntas_store::new_id)).unwrap().unwrap();

        // Nothing of the desk's daemon or its files is reachable from here:
        // only the store.
        let page = shared_lists::page(&third, &ListsQuery { project: None, key: Some(KEY.into()), page: None }, now(), None).unwrap().unwrap();
        assert_eq!(page.lists.len(), 1);
        assert_eq!((page.lists[0].key.as_str(), page.lists[0].holder.session.as_str()), (KEY, s.as_str()));
        assert_eq!(page.lists[0].holder.health, Some(gruntas_client::status::Health::Serving));
        assert_eq!(page.tasks.as_ref().map(|t| t.tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>()), Some(vec!["a".to_string(), "b".into()]));
        assert_eq!(page.decisions.iter().map(|d| d.question.as_str()).collect::<Vec<_>>(), ["Which first?"]);
        assert!(!p.third.dir.join("lists.json").exists(), "the third machine read no lists.json of its own");
    }

    /// R-CST-4: a write that would seal a list over 256 KiB is refused
    /// naming the cap, and keeps nothing.
    #[test]
    fn cs04_a_list_that_would_seal_over_the_cap_is_refused_naming_it() {
        let p = person();
        let desk = p.shared(&p.desk);
        let s = session(1);
        take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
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
        assert_eq!(kept.list(PROJECT, KEY).unwrap().reference, None, "lists.json kept nothing");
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
        let done = Activity::List { session_id: s.clone(), key: "done".into(), title: "Done".into(), reference: None, tasks: vec![], state: Some(ListState::Completed), pr: None };
        take(&p.desk.dir, &done, &who(&s, &[&s]), Some(&desk), t0).unwrap();
        for i in 0..gruntas_client::lists::MAX_UNFINISHED_LISTS {
            take(&p.desk.dir, &list(&s, &format!("k{i}"), vec![]), &who(&s, &[&s]), Some(&desk), t0).unwrap();
        }
        let other = session(2);
        let e = take(&p.laptop.dir, &list(&other, "one-more", vec![]), &who(&other, &[&other]), Some(&laptop), t0).unwrap_err();
        assert_eq!(e.code(), "over_cap", "{e}");
        assert!(p.read("done").is_some());

        // Eight days on, the desk's holder gone, the laptop's next write in
        // the project removes it.
        p.head(&p.desk, &desk, &[], t0);
        let later = t0 + jiff::SignedDuration::from_hours(8 * 24);
        take(&p.laptop.dir, &list(&other, "k0", vec![task("x")]), &who(&other, &[&other]), Some(&laptop), later).unwrap();
        assert_eq!(p.read("done"), None);
        assert_eq!(p.shared(&p.third).lists(Some(PROJECT)).unwrap().len(), gruntas_client::lists::MAX_UNFINISHED_LISTS);
    }
}

/// CS05 — Queue offline list edits and upload existing lists.
///
/// The CS04 machines, the desk reaching the stand-in through a proxy the
/// test takes down and brings back: "the stand-in down" as the desk sees
/// it, the other machines still reaching it.
mod cs05 {
    use super::cs04::{list, now, person, session, task, who, Machine, Person, KEY, PROJECT};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::lists::{Choice, DecisionState, Refusal};
    use gruntas_client::protocol::{Attendance, Origin, OriginKind};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::daemon::lists::{take, Asker, Caller, Claim, Store};
    use gruntas_harness::sync::list_outbox;
    use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
    use std::collections::HashSet;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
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
            let (down, writes_down) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let (d, w) = (down.clone(), writes_down.clone());
            std::thread::spawn(move || {
                for c in l.incoming() {
                    let Ok(c) = c else { continue };
                    if d.load(Ordering::SeqCst) {
                        continue;
                    }
                    let Ok(up) = TcpStream::connect(registry) else { continue };
                    for (from, to, writes) in [(c.try_clone().unwrap(), up.try_clone().unwrap(), Some(w.clone())), (up, c, None)] {
                        let d = d.clone();
                        std::thread::spawn(move || pipe(from, to, &d, writes.as_deref()));
                    }
                }
            });
            Proxy { url, down, writes_down }
        }

        fn set_down(&self, down: bool) {
            self.down.store(down, Ordering::SeqCst);
        }
    }

    fn pipe(mut from: TcpStream, mut to: TcpStream, down: &AtomicBool, writes: Option<&AtomicBool>) {
        from.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut buf = [0u8; 16 * 1024];
        loop {
            if down.load(Ordering::SeqCst) {
                let _ = from.shutdown(std::net::Shutdown::Both);
                let _ = to.shutdown(std::net::Shutdown::Both);
                return;
            }
            match from.read(&mut buf) {
                Ok(n) if n > 0 && buf.starts_with(b"PUT ") && writes.is_some_and(|w| w.load(Ordering::SeqCst)) => {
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
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return,
            }
        }
    }

    /// `m`'s handle on the store through `url`.
    fn shared_via(p: &Person, m: &Machine, url: &str) -> Shared {
        Shared::connect(Keys { api: Arc::new(m.client(url)), device: m.device.id(), signing: m.signing(), keys: UserKeys::new(p.user.clone(), []).unwrap(), chain: p.chain.clone() }).unwrap()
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
        take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();

        px.set_down(true);
        let (l, _) = take(&p.desk.dir, &list(&s, KEY, vec![task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        assert_eq!(l.tasks.len(), 2, "taken on the desk");
        assert!(list_outbox::pending(&p.desk.dir));
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1), "nothing reached the store");

        let kid = Asker { caller: Caller { session: child.clone(), started_by: Some(s.clone()), continues: None }, project: PROJECT.into(), here: HashSet::from([child.clone()]), hosted: HashSet::from([child.clone()]) };
        take(&p.laptop.dir, &list(&child, KEY, vec![task("c")]), &kid, Some(&laptop), now()).unwrap();
        assert_eq!(p.read(KEY).map(sorted), Some((2, s.clone(), ids(&["a", "c"]))));

        px.set_down(false);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(sorted), Some((3, s.clone(), ids(&["a", "b", "c"]))), "one list, both machines' tasks");
        assert_eq!(p.shared(&p.third).lists(None).unwrap().len(), 1, "no duplicate");
        assert!(!list_outbox::pending(&p.desk.dir), "the outbox is empty");
        // Sent once: another flush writes nothing.
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(|r| r.0), Some(3));
    }

    /// D22: two machines whose lists.json each hold the key upload one
    /// list: tasks merged by id, every open decision kept, the most
    /// recently updated copy's holder and title winning.
    #[test]
    fn cs05_two_machines_with_one_key_in_their_lists_json_upload_one_list_with_both_sets_of_tasks() {
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (a, b) = (session(1), session(2));
        let (t1, t2) = (now() - jiff::SignedDuration::from_secs(60), now());
        // Kept before the store, as an older daemon kept them.
        let claim = |holder: &str, title: &str, tasks| Claim { title: title.into(), reference: None, tasks, holder: holder.into(), started_by: None };
        Store::update(&p.desk.dir, t1, |s| {
            s.put(PROJECT, KEY, claim(&a, "the desk's", vec![task("a"), task("shared")]), t1)?;
            let ask = serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap();
            s.ask(PROJECT, KEY, ask, &a, t1, gruntas_store::new_id).map(|_| ())
        })
        .unwrap()
        .unwrap();
        Store::update(&p.laptop.dir, t2, |s| s.put(PROJECT, KEY, claim(&b, "the laptop's", vec![task("b"), task("shared")]), t2).map(|_| ())).unwrap().unwrap();

        assert!(list_outbox::pending(&p.desk.dir));
        assert!(list_outbox::flush(&p.desk.dir, now(), &desk));
        assert!(list_outbox::flush(&p.laptop.dir, now(), &laptop));

        let all = p.shared(&p.third).lists(None).unwrap();
        assert_eq!(all.len(), 1, "one list: {all:?}");
        assert_eq!(p.read(KEY).map(sorted), Some((2, b.clone(), ids(&["a", "b", "shared"]))));
        assert_eq!(all[0].record.list.title, "the laptop's", "the later copy's title");
        assert_eq!(all[0].record.decisions.iter().map(|d| (d.question.as_str(), d.state)).collect::<Vec<_>>(), [("Which first?", DecisionState::Open)], "the desk's open decision kept");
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
            take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
            px.set_down(true);
            take(&p.desk.dir, &list(&s, KEY, vec![task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        }
        // The daemon is gone; its outbox is on disk, private.
        let outbox = p.desk.dir.join(list_outbox::OUTBOX);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&outbox).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1));

        px.set_down(false);
        let desk = p.shared(&p.desk);
        assert!(list_outbox::pending(&p.desk.dir));
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(sorted), Some((2, s.clone(), ids(&["a", "b"]))));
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
        take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        px.set_down(true);
        take(&p.desk.dir, &list(&s, KEY, vec![task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        px.set_down(false);
        px.writes_down.store(true, Ordering::SeqCst);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(|r| r.0), Some(1), "nothing written");
        assert!(list_outbox::pending(&p.desk.dir), "still queued");
        px.writes_down.store(false, Ordering::SeqCst);
        list_outbox::flush(&p.desk.dir, now(), &desk);
        assert_eq!(p.read(KEY).map(sorted), Some((2, s.clone(), ids(&["a", "b"]))));
        assert!(!list_outbox::pending(&p.desk.dir));
    }

    /// D17: a replay after the list was claimed elsewhere is dropped — the
    /// claimer's list stays as it is — and the session's next list call
    /// says so, once.
    #[test]
    fn cs05_a_replay_after_the_list_was_claimed_elsewhere_is_dropped_and_the_next_gruntas_list_says_so() {
        let p = person();
        let px = Proxy::to(p._registry.addr());
        let (desk, laptop) = (shared_via(&p, &p.desk, &px.url), p.shared(&p.laptop));
        let (s, stranger) = (session(1), session(2));
        p.head(&p.desk, &desk, &[&s], now());
        take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();

        px.set_down(true);
        take(&p.desk.dir, &list(&s, KEY, vec![task("b")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        // The desk's head no longer names its session (it went quiet): the
        // laptop's session claims the list.
        p.head(&p.desk, &p.shared(&p.desk), &[], now());
        take(&p.laptop.dir, &list(&stranger, KEY, vec![task("c")]), &who(&stranger, &[&stranger]), Some(&laptop), now()).unwrap();
        assert_eq!(p.read(KEY).map(sorted), Some((2, stranger.clone(), ids(&["a", "c"]))));

        px.set_down(false);
        // The session's next list call replays the outbox first: the
        // claimer's list, live on the laptop, stays as it is.
        p.head(&p.laptop, &laptop, &[&stranger], now());
        let e = take(&p.desk.dir, &list(&s, KEY, vec![task("d")]), &who(&s, &[&s]), Some(&desk), now()).unwrap_err();
        assert_eq!(e, Refusal::LiveHolder { holder: stranger.clone() });
        assert_eq!(p.read(KEY).map(sorted), Some((2, stranger.clone(), ids(&["a", "c"]))), "the replay is dropped");
        assert!(!list_outbox::pending(&p.desk.dir));
        let cached = Store::read(&p.desk.dir, now()).unwrap();
        assert_eq!(cached.list(PROJECT, KEY).map(|l| l.holder.session.clone()), Some(stranger.clone()), "the desk's cache is the store's");

        // gruntas_list reads what it is to be told after the call too.
        let told = list_outbox::told(&p.desk.dir, &s);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains(KEY) && told[0].contains("dropped") && told[0].contains(&stranger), "{}", told[0]);
        assert!(list_outbox::told(&p.desk.dir, &s).is_empty(), "said once");
        assert!(list_outbox::told(&p.desk.dir, &stranger).is_empty(), "to that session only");
    }

    /// D22: an older device's decide, delivered to a new daemon as a host
    /// command, is judged as today (the decide setting; never the asking
    /// session) and the answer lands in the list record.
    #[test]
    fn cs05_an_older_devices_decide_to_a_new_daemon_is_judged_as_today_and_lands_in_the_list_record() {
        let p = person();
        let desk = p.shared(&p.desk);
        let s = session(1);
        take(&p.desk.dir, &list(&s, KEY, vec![task("a")]), &who(&s, &[&s]), Some(&desk), now()).unwrap();
        let ask = gruntas_client::lists::LocalCall::Ask { session: s.clone(), list: KEY.into(), decision: Box::new(serde_json::from_value(serde_json::json!({ "key": "order", "question": "Which first?", "options": ["a", "b"] })).unwrap()) };
        let caller = Caller { session: s.clone(), ..Caller::default() };
        let d = shared_lists::update(&p.desk.dir, now(), Some(&desk), Some(PROJECT), |st, _| gruntas_harness::daemon::lists::local(st, &ask, &caller, Some(PROJECT), now(), gruntas_store::new_id)).unwrap().unwrap().decision.unwrap();
        // The daemon's handle, as `gruntas host` installs it.
        let held = std::sync::Mutex::new(Some(desk));
        shared_lists::install(Box::new(move || held.lock().unwrap().take().ok_or_else(|| "connected once".to_string())));

        let sessions = p.desk.dir.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let from = p.laptop.device.id().to_string();
        let request = |origin: Origin, choice: &str| DecideRequest { decision: d.id.clone(), choice: Choice::Option(choice.into()), origin, approval: None };
        // The asking session's own answer is refused, as today.
        let own = Origin { kind: OriginKind::Agent, session_id: Some(s.clone()), device: None, attendance: Some(Attendance::Attended), via: None, role: None };
        let e = gruntas_harness::sync::lists::answer(&p.desk.dir, &sessions, "user", &from, &request(own, "a"), now()).unwrap().unwrap_err();
        assert_eq!(e.code(), "not_permitted", "{e}");
        let open = p.shared(&p.third).list(PROJECT, KEY).unwrap().unwrap();
        assert_eq!(open.record.decisions[0].state, DecisionState::Open);

        // A person's answer passes, and is in the list record.
        let person_origin = Origin { kind: OriginKind::Person, session_id: None, device: Some("laptop".into()), attendance: None, via: None, role: None };
        let answered = gruntas_harness::sync::lists::answer(&p.desk.dir, &sessions, "user", &from, &request(person_origin, "b"), now()).unwrap().unwrap();
        assert_eq!(answered.state, DecisionState::Answered);
        let held = p.shared(&p.third).list(PROJECT, KEY).unwrap().unwrap();
        assert_eq!(held.version, open.version + 1);
        let in_store = &held.record.decisions[0];
        assert_eq!((in_store.state, in_store.answer.as_ref().map(|a| (a.choice.clone(), a.by.device.clone()))), (DecisionState::Answered, Some((Choice::Option("b".into()), from))));
    }
}

/// CS06 — Answer decisions with signed intents and holder rulings.
mod cs06 {
    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_an_agents_answer_then_a_persons_before_apply_applies_the_persons_and_shows_the_agents_replaced() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_persons_answer_after_apply_reads_already_applied() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_the_asker_or_a_session_it_started_on_another_machine_is_refused() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_an_answer_while_the_holders_machine_is_down_shows_queued_and_is_applied_when_it_returns() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_free_text_from_a_remote_surface_without_the_fresh_verification_is_refused() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_person_answer_signed_by_another_machines_daemon_is_judged_as_an_agents() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_of_two_person_answers_before_apply_the_later_is_applied() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_a_retracted_intent_is_never_applied_and_an_expired_one_is_refused_with_its_reason() {
        unimplemented!("CS06");
    }

    #[test]
    #[ignore = "pending CS06: answer decisions with signed intents and holder rulings"]
    fn cs06_no_decide_host_command_is_sent_to_a_capable_machine() {
        unimplemented!("CS06");
    }
}

/// CS07 — Move the change log into the store. alpha's daemon as
/// `boards::tick` runs it: its change log kept by `god::changes::Watch`,
/// handed to its publisher, which writes it as segments its head names;
/// read on bravo as gruntas_changes and the designated daemon read it
/// (`status_store::read`, then `god::changes::after`).
mod cs07 {
    use super::cs03::{machine, person, task, Daemon, Person};
    use gruntas_client::host_command::Change;
    use gruntas_client::status::{Task, TaskState};
    use gruntas_harness::sync::god::changes::{after, Watch};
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
    fn tick(d: &mut Daemon, dir: &std::path::Path, watch: &mut Watch, tasks: Vec<Task>, at: Instant) {
        d.announce(true);
        d.publisher.refreshed();
        watch.observe(dir, &tasks, jiff::Timestamp::now());
        d.publisher.log(watch.log());
        let b = d.board(tasks);
        d.publisher.publish(&b, &d.a, at).unwrap();
    }

    fn states(changes: &[Change], session: &str) -> Vec<TaskState> {
        changes.iter().filter(|c| c.session == session).filter_map(|c| c.state).collect()
    }

    #[test]
    fn cs07_working_input_required_working_between_two_looks_shows_all_three_in_gruntas_changes() {
        let mut p = person("cs07-three");
        let dir = daemon_dir(&p, "alpha");
        let mut watch = Watch::default();
        let base = Instant::now();
        tick(&mut p.alpha, &dir, &mut watch, vec![task("a-0", TaskState::Working)], base);
        // The first look: what it read to is the next since.
        let first = p.bravo.read_from(&p.cache, None);
        let log = machine(&first, &p.alpha).changes.clone().expect("read from the store");
        let since = after(log, "").at;
        // Within a few seconds, a session works, asks for input and works
        // again: each a look of the daemon, a second apart, the last
        // write past the segment's coalescing.
        for (i, state) in [TaskState::Working, TaskState::InputRequired, TaskState::Working].into_iter().enumerate() {
            tick(&mut p.alpha, &dir, &mut watch, vec![task("a-0", TaskState::Working), task("a-1", state)], base + Duration::from_secs(i as u64 + 1));
        }
        tick(&mut p.alpha, &dir, &mut watch, vec![task("a-0", TaskState::Working), task("a-1", TaskState::Working)], base + Duration::from_secs(9));
        // The second look: all three, though its session record shows
        // only the last.
        let second = p.bravo.read_from(&p.cache, None);
        let a = machine(&second, &p.alpha);
        assert!(a.reports.is_empty(), "{:?}", a.reports);
        let told = after(a.changes.clone().unwrap(), &since);
        assert_eq!(states(&told.changes, "a-1"), [TaskState::Working, TaskState::InputRequired, TaskState::Working], "{told:?}");
        assert!(states(&told.changes, "a-0").is_empty(), "nothing before the since: {told:?}");
    }

    /// The stand-in, misbehaving: every feed it answers leaves out alpha's
    /// change-log segments.
    struct NoSegments<'a>(&'a gruntas_api::Client);

    impl gruntas_harness::sync::status_store::Source for NoSegments<'_> {
        fn feed(&self, since: u64) -> Result<gruntas_api::state::Feed, gruntas_api::Error> {
            let mut feed = self.0.state_feed(since, Duration::ZERO)?;
            feed.records.retain(|r| r.kind != gruntas_api::state::Kind::Changes);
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
        tick(&mut p.alpha, &dir, &mut watch, vec![task("a-1", TaskState::Working)], Instant::now());
        let hostile = NoSegments(&p.bravo.a.api);
        let reading = p.bravo.read_from(&p.cache, Some(&hostile));
        let a = machine(&reading, &p.alpha);
        assert!(a.reports.iter().any(|r| r.contains("withheld 1 of its records")), "{:?}", a.reports);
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

        fn ask(&self, _: &gruntas_client::e2e::DeviceId, command: &gruntas_client::host_command::HostCommand) -> Result<gruntas_client::host_command::HostAnswer, (String, String)> {
            let tag = serde_json::to_value(command).ok().and_then(|v| v["type"].as_str().map(str::to_string)).unwrap_or_default();
            self.asked.lock().unwrap().push(tag);
            Err(("host_silent".into(), "this test's machines answer nothing".into()))
        }
    }

    /// Each tool called, and what it answered.
    type Results = std::sync::Arc<std::sync::Mutex<Vec<(String, Result<serde_json::Value, String>)>>>;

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
        fn run<'a>(&'a self, _: &'a gruntas_harness::assistant::Run, tools: &'a dyn gruntas_harness::assistant::Tools) -> gruntas_harness::engine::BoxFuture<'a, Result<gruntas_harness::assistant::RunEnd, gruntas_harness::assistant::RunError>> {
            Box::pin(async move {
                let ran = self.script.run(&mut |name, args| {
                    let mut call = tools.call(name, args);
                    match std::future::Future::poll(call.as_mut(), &mut std::task::Context::from_waker(std::task::Waker::noop())) {
                        std::task::Poll::Ready(r) => r,
                        std::task::Poll::Pending => Err("the tool did not answer at once".into()),
                    }
                });
                self.results.lock().unwrap().extend(ran.calls.into_iter().map(|c| (c.call.name, c.result)));
                Ok(gruntas_harness::assistant::RunEnd { tools: self.script.tools(), output: ran.output })
            })
        }
    }

    /// R-CST-19: over ten minutes of looks, the designated daemon (alpha)
    /// collects bravo's changes and reads every list and decision from the
    /// store, its triage run's changes and lists tools too, and asks
    /// neither machine for its lists or changes.
    #[test]
    fn cs07_the_designated_daemon_sends_no_lists_or_changes_command_to_a_capable_machine() {
        use gruntas_client::assistant::{tool, AssistantRecord, Designation, DEFAULT_BRIEF};
        use gruntas_client::lists::NewDecision;
        use gruntas_harness::daemon::lists::{take, Asker, Caller};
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
        tick(&mut p.alpha, &alpha_dir, &mut alpha_watch, vec![task("a-1", TaskState::Working)], base);
        tick(&mut p.bravo, &bravo_dir, &mut bravo_watch, vec![task(HOLDER, TaskState::Working)], base);
        let shared = |d: &Daemon| Shared::connect(Keys { api: d.a.api.clone(), device: d.a.device, signing: gruntas_client::e2e::SigningKey::from_secret(&d.signing.secret_bytes()[..]).unwrap(), keys: gruntas_client::user_key::UserKeys::new(d.a.keys.newest().clone(), []).unwrap(), chain: d.a.chain.clone() }).unwrap();
        let (on_alpha, on_bravo) = (Arc::new(shared(&p.alpha)), shared(&p.bravo));
        // bravo's session holds a list in the store.
        let who = Asker { caller: Caller { session: HOLDER.into(), ..Caller::default() }, project: PROJECT.into(), here: [HOLDER.to_string()].into(), hosted: [HOLDER.to_string()].into() };
        let list = gruntas_client::protocol::Activity::List { session_id: HOLDER.into(), key: "billing".into(), title: "Billing".into(), reference: None, tasks: Vec::new(), state: None, pr: None };
        take(&bravo_dir, &list, &who, Some(&on_bravo), Timestamp::now()).unwrap();

        // The assistant designates alpha, reaching both.
        let person_id = p.alpha.a.api.user_id().unwrap();
        let (alpha_id, bravo_id) = (p.alpha.a.device, p.bravo.a.device);
        let t0 = Timestamp::now();
        let record = AssistantRecord {
            epoch: 1,
            designation: Some(Designation { device: alpha_id.to_string(), account: "claude:work".into(), harness: None, epoch: 1, previous: None, reach: vec![alpha_id.to_string(), bravo_id.to_string()], lease_start: (t0 - SignedDuration::from_mins(1)).to_string(), brief: DEFAULT_BRIEF.into() }),
            ..AssistantRecord::default()
        };
        let registry = gruntas_client::assistant::fake::MemoryRegistry::new();
        let records = registry.as_device(alpha_id);
        let reader = Reader { person: &person_id, keys: &p.alpha.a.keys, chain: &p.alpha.a.chain };
        Keeper::new(alpha_id, None).update_assistant(&records, &reader, &p.alpha.signing, |r| *r = record.clone()).unwrap();

        let asked = Asked { online: vec![alpha_id.to_string(), bravo_id.to_string()], asked: Mutex::default() };
        let results = Arc::new(Mutex::new(Vec::new()));
        let script = gruntas_client::assistant::fake::ScriptedRun::new()
            .call(tool::CHANGES, json!({ "since": (t0 - SignedDuration::from_hours(1)).to_string() }))
            .call(tool::LISTS, json!({}))
            .call(tool::DECISIONS, json!({}))
            .saying("Looked.");
        let adapter = |_: &Designation| -> Result<Box<dyn gruntas_harness::assistant::Adapter>, gruntas_harness::assistant::RunError> { Ok(Box::new(Scripted { script: script.clone(), results: results.clone() })) };
        let cache = p.cache.join("designated-cache.json");
        let mut daemon = Designated::new(alpha_id, None, jiff::tz::TimeZone::UTC);
        let look = |daemon: &mut Designated, now: Timestamp| {
            let fleet = FromStore::new(&asked, status_store::Reader { api: &p.alpha.a.api, keys: &p.alpha.a.keys, chain: &p.alpha.a.chain, cache: Some(&cache) }, Some(on_alpha.clone()));
            let w = World { me: alpha_id, person: &person_id, keys: &p.alpha.a.keys, chain: &p.alpha.a.chain, signing: &p.alpha.signing, store: &records, fleet: &fleet, dir: &alpha_dir, adapter: &adapter };
            daemon.look(&w, now)
        };
        let mut ran = look(&mut daemon, t0);
        // Then a decision opens on bravo's list: its change log says so.
        let ask = NewDecision { key: "db".into(), question: "Which database?".into(), options: vec!["Postgres".into(), "SQLite".into()], reversible: true, ..NewDecision::default() };
        shared_lists::update(&bravo_dir, Timestamp::now(), Some(&on_bravo), Some(PROJECT), |s, _| s.ask(PROJECT, "billing", ask.clone(), HOLDER, Timestamp::now(), || "dec-1".into()).map(|_| ())).unwrap().unwrap();
        tick(&mut p.bravo, &bravo_dir, &mut bravo_watch, vec![task(HOLDER, TaskState::Working)], base + Duration::from_secs(6));
        let mut now = t0;
        while now < t0 + SignedDuration::from_mins(10) {
            now += SignedDuration::from_secs(10);
            ran.extend(look(&mut daemon, now));
        }
        assert!(asked.asked.lock().unwrap().iter().all(|c| c != "lists" && c != "changes"), "{:?}", asked.asked.lock().unwrap());
        assert!(!ran.is_empty() && ran.iter().all(|r| r.ended.is_ok()), "the decision opened started a run: {ran:?}");
        let results = results.lock().unwrap();
        let result = |name: &str| results.iter().find(|(n, _)| n == name).and_then(|(_, r)| r.as_ref().ok()).cloned().unwrap_or_else(|| panic!("{name}: {results:?}"));
        let changes = result(tool::CHANGES).to_string();
        assert!(changes.contains("decisionOpened"), "bravo's changes, from the store: {changes}");
        assert!(result(tool::LISTS).to_string().contains("Billing"), "{results:?}");
        let decisions = result(tool::DECISIONS);
        let d = decisions["decisions"].as_array().unwrap().iter().find(|d| d["decision"]["question"] == "Which database?").unwrap_or_else(|| panic!("{decisions}"));
        assert_eq!(d["machine"], bravo_id.to_string(), "the machine hosting its holder, which judges it: {d}");
    }

    #[test]
    fn cs07_an_offline_machines_changes_up_to_its_last_head_are_listed_marked_last_known() {
        let mut p = person("cs07-offline");
        let dir = daemon_dir(&p, "alpha");
        let mut watch = Watch::default();
        let base = Instant::now();
        tick(&mut p.alpha, &dir, &mut watch, vec![task("a-1", TaskState::Working)], base);
        tick(&mut p.alpha, &dir, &mut watch, vec![task("a-1", TaskState::InputRequired)], base + Duration::from_secs(6));
        // Stopped: its presence withdrawn, its records left.
        p.alpha.a.api.delete_presence().unwrap();
        let reading = p.bravo.read_from(&p.cache, None);
        let a = machine(&reading, &p.alpha);
        let live = a.live.as_ref().unwrap();
        assert!(!live.fresh && live.head_received_at.is_some(), "last known, from its head: {a:?}");
        assert!(a.reports.is_empty(), "every segment its head names was served: {:?}", a.reports);
        let told = after(a.changes.clone().unwrap(), "");
        assert_eq!(states(&told.changes, "a-1"), [TaskState::Working, TaskState::InputRequired]);
    }
}

/// CS08 — Deliver host commands over the daemon's long-poll.
mod cs08 {
    #[test]
    #[ignore = "pending CS08: deliver host commands over the daemon's long-poll"]
    fn cs08_gruntas_message_to_an_idle_session_on_another_online_machine_arrives_within_2_s() {
        unimplemented!("CS08");
    }

    #[test]
    #[ignore = "pending CS08: deliver host commands over the daemon's long-poll"]
    fn cs08_a_dropped_long_poll_reconnects_and_no_command_is_lost_or_run_twice() {
        unimplemented!("CS08");
    }
}

/// CS09 — Run the inbox and push from the store.
mod cs09 {
    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_the_inbox_renders_from_cache_before_the_network_answers_then_catches_up_from_the_feed() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_an_inbox_answer_is_a_signed_intent_the_fold_accepts_and_shows_sent_queued_then_the_ruling() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_free_text_without_the_passkey_ceremony_cannot_be_sent() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_a_push_contains_no_record_content() {
        unimplemented!("CS09");
    }

    #[test]
    #[ignore = "pending CS09: run the inbox and push from the store"]
    fn cs09_continue_on_another_machine_with_the_holders_machine_off_moves_the_session_and_the_list_follows() {
        unimplemented!("CS09");
    }
}
