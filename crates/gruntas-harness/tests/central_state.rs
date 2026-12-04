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
mod cs03 {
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
    struct Daemon {
        a: Announcer,
        publisher: Publisher,
        signing: SigningKey,
        name: &'static str,
    }

    /// The stand-in, and alpha and bravo on the person's list.
    struct Person {
        _registry: gruntas_devregistry::Running,
        alpha: Daemon,
        bravo: Daemon,
        cache: PathBuf,
    }

    fn person(test: &str) -> Person {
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

    fn task(id: &str, state: TaskState) -> Task {
        let now = jiff::Timestamp::now().to_string();
        let mut t = Task { id: id.into(), status: TaskStatus { state, message: Some(Message::text(format!("{id}-m"), format!("{id} at work"))), timestamp: now.clone() }, history: Vec::new(), metadata: TaskMetadata::default() };
        let g = &mut t.metadata.gruntas;
        g.health = Some(Field::harness(Health::Serving));
        g.project = Some(Field::harness("github.com/acme/app".into()));
        g.last_activity = Some(Field::harness(now));
        t
    }

    impl Daemon {
        fn board(&self, tasks: Vec<Task>) -> Board {
            Board { device: self.a.device.to_string(), published_at: jiff::Timestamp::now().to_string(), sessions: tasks.iter().map(|t| t.id.clone()).collect(), tasks, load_history: Vec::new() }
        }

        /// Its presence, naming the `state` capability or not.
        fn announce(&self, capable: bool) {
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
        fn read_from(&self, cache: &std::path::Path, source: Option<&dyn Source>) -> Reading {
            let r = status_store::Reader { api: &self.a.api, keys: &self.a.keys, chain: &self.a.chain, cache: Some(&cache.join(format!("{}-{}", self.name, status_store::CACHE_FILE))) };
            match source {
                Some(s) => status_store::read_from(&r, s).unwrap(),
                None => status_store::read(&r).unwrap(),
            }
        }
    }

    fn machine<'a>(reading: &'a Reading, d: &Daemon) -> &'a Read {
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
mod cs04 {
    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_one_repository_over_ssh_on_one_machine_and_https_on_another_names_one_list() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_two_machines_creating_one_key_at_once_leave_one_list_with_both_sets_of_tasks_merged_by_id() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_session_taken_to_another_machine_keeps_its_list_and_the_take_writes_no_list_version() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_new_session_after_a_rollover_takes_the_list_over_in_one_write() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_a_holder_whose_heads_went_stale_can_be_claimed_and_one_with_a_fresh_head_cannot() {
        unimplemented!("CS04");
    }

    #[test]
    #[ignore = "pending CS04: keep one list across machines"]
    fn cs04_gruntas_lists_from_a_third_machine_shows_the_list_with_no_lists_command_sent() {
        unimplemented!("CS04");
    }
}

/// CS05 — Queue offline list edits and upload existing lists.
mod cs05 {
    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_tasks_added_with_the_stand_in_down_land_on_reconnect_merged_with_another_machines() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_two_machines_with_one_key_in_their_lists_json_upload_one_list_with_both_sets_of_tasks() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_the_outbox_outlives_a_daemon_restart() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_a_replay_after_the_list_was_claimed_elsewhere_is_dropped_and_the_next_gruntas_list_says_so() {
        unimplemented!("CS05");
    }

    #[test]
    #[ignore = "pending CS05: queue offline list edits and upload existing lists"]
    fn cs05_an_older_devices_decide_to_a_new_daemon_is_judged_as_today_and_lands_in_the_list_record() {
        unimplemented!("CS05");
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

/// CS07 — Move the change log into the store.
mod cs07 {
    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_working_input_required_working_between_two_looks_shows_all_three_in_gruntas_changes() {
        unimplemented!("CS07");
    }

    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_the_designated_daemon_sends_no_lists_or_changes_command_to_a_capable_machine() {
        unimplemented!("CS07");
    }

    #[test]
    #[ignore = "pending CS07: move the change log into the store"]
    fn cs07_an_offline_machines_changes_up_to_its_last_head_are_listed_marked_last_known() {
        unimplemented!("CS07");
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
