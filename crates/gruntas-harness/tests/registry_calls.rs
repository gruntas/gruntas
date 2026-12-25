//! What gruntas asks of the registry, counted: a device with hundreds of
//! synced sessions reads its machines for a few calls and its sessions a
//! few at a time, and a publisher with hundreds of records to seal again
//! keeps to the registry's 120 writes a minute (gruntas-devregistry's
//! `KEYED_BURST`), what people see first. On a shifted clock: no test waits
//! a minute out.

#![cfg(unix)]

use gruntas_api::state::{Kind as WireKind, Stored};
use gruntas_api::sync::ListPost;
use gruntas_api::Client;
use gruntas_client::device_chain::{Chain, Change, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, hex, DeviceKey, DeviceSigner, SessionKey, SigningKey};
use gruntas_client::session_record;
use gruntas_client::status::{Board, Field, Health, Message, Task, TaskMetadata, TaskState, TaskStatus};
use gruntas_client::store::ledger::Activity;
use gruntas_client::sync::store::{self, HostedOn, Index};
use gruntas_client::sync::Tailnet;
use gruntas_client::user_key::{UserKey, UserKeys};
use gruntas_harness::sync::announce::Announcer;
use gruntas_harness::sync::hosts;
use gruntas_harness::sync::ledger::{Day, Source};
use gruntas_harness::sync::status_store::{self, Publisher};
use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const T0: u64 = 1_790_000_000;

struct Machine {
    device: DeviceKey,
    signing: SigningKey,
    name: &'static str,
}

impl Machine {
    fn new(name: &'static str) -> Machine {
        Machine { device: DeviceKey::generate(), signing: SigningKey::generate(), name }
    }

    fn subject(&self) -> Subject {
        Subject { kind: Kind::Device, name: self.name.into(), os: "linux".into(), device: self.device.public(), signing: self.signing.public() }
    }

    fn id(&self) -> String {
        self.device.id().to_string()
    }
}

/// A request the registry answered: method, path, status, and when.
type Call = (String, String, u16, Instant);
/// How the registry is to treat a request: a refusal, or none.
type Rule = Box<dyn Fn(&str, &str) -> Option<(u16, &'static str, u32)> + Send + Sync>;

/// A person with alpha, bravo and charlie on their list, and what the
/// registry was asked: method, path and status, with when.
struct World {
    url: String,
    shift: Arc<AtomicI64>,
    seen: Arc<Mutex<Vec<Call>>>,
    rule: Arc<Mutex<Option<Arc<Rule>>>>,
    machines: [Machine; 3],
    chain: Chain,
    user: UserKey,
    _registry: gruntas_devregistry::Running,
}

fn world() -> World {
    let shift = Arc::new(AtomicI64::new(0));
    let seen: Arc<Mutex<Vec<Call>>> = Arc::default();
    let rule: Arc<Mutex<Option<Arc<Rule>>>> = Arc::default();
    let (log, now) = (seen.clone(), rule.clone());
    let config = gruntas_devregistry::Config {
        clock: Some(gruntas_devregistry::shifted_clock(shift.clone())),
        asked: Some(Arc::new(move |m, p| {
            let rule = now.lock().unwrap().clone();
            rule.and_then(|r| r(m, p))
        })),
        answered: Some(Arc::new(move |m, p, status| log.lock().unwrap().push((m.into(), p.into(), status, Instant::now())))),
        ..Default::default()
    };
    let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), config).unwrap();
    let url = format!("{}/v1", registry.url());
    let machines = ["alpha", "bravo", "charlie"].map(Machine::new);
    let [alpha, bravo, charlie] = &machines;
    let entries = |b: &[SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
    let wraps = |user: &UserKey, to: &[&Machine]| to.iter().map(|m| (m.id(), hex(&user.wrap_to(&m.device.public()).unwrap()))).collect();
    let (chain, start) = Chain::start(alpha.subject(), &alpha.signing, None, T0).unwrap();
    let first = client(&url, alpha);
    first.init_device_list(&ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: wraps(&start.newest, &[alpha]), start_over: false }).unwrap();
    let (chain, added) = chain.batch(&start.newest, vec![Change::Add(bravo.subject()), Change::Add(charlie.subject())], alpha.device.id(), &alpha.signing, T0 + 1).unwrap();
    first.append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: wraps(&added.newest, &[bravo, charlie]), start_over: false }).unwrap();
    for m in [bravo, charlie] {
        client(&url, m).claim_key_device().unwrap();
    }
    World { url, shift, seen, rule, chain, user: added.newest, machines, _registry: registry }
}

fn client(url: &str, m: &Machine) -> Client {
    let signing = SigningKey::from_secret(&m.signing.secret_bytes()[..]).unwrap();
    Client::new(url, &format!("krowk_sk_calls#{}", m.name)).signed_by(DeviceSigner::new(m.device.id(), signing).shared())
}

fn node(name: &str) -> Tailnet {
    Tailnet { name: name.into(), dns_name: format!("{name}.tail1.ts.net"), ips: vec!["100.64.0.2".parse().unwrap()] }
}

fn session_id(n: usize) -> String {
    format!("01a0ec7b-2222-7000-8000-{n:012x}")
}

impl World {
    fn keys(&self) -> UserKeys {
        UserKeys::new(self.user.clone(), []).unwrap()
    }

    fn rule(&self, r: impl Fn(&str, &str) -> Option<(u16, &'static str, u32)> + Send + Sync + 'static) {
        *self.rule.lock().unwrap() = Some(Arc::new(Box::new(r)));
    }

    /// Session `n` made on `signer`, `host` in its index with `tailnet`;
    /// each written after the one before.
    fn session(&self, n: usize, signer: &Machine, host: &Machine, tailnet: Option<&str>) {
        // The stand-in takes 120 of these a minute.
        self.shift.fetch_add(600, Ordering::SeqCst);
        let (id, key) = (session_id(n), SessionKey::generate());
        let raw = gruntas_client::sync::uuid(&id);
        let index = Index { title: format!("session {n}"), host: Some(HostedOn { device: host.id(), tailnet: tailnet.map(node) }), ..Default::default() };
        let sealed = hex(&e2e::seal_session_index(&key, &raw, &serde_json::to_vec(&index).unwrap()));
        let wrapped = e2e::seal_session_key(&key, &raw, &self.keys(), self.chain.generation()).unwrap();
        let signature = session_record::sign(&raw, &wrapped, session_record::SEAL_USER, &self.user, &signer.signing).unwrap();
        client(&self.url, &self.machines[0]).put_sync_session(&id, &hex(&wrapped), Some((&hex(&signature), &signer.id())), Some(&sealed), None).unwrap();
    }

    /// The session calls made since `from`: listings, and indexes read.
    fn session_calls(&self, from: usize) -> (usize, Vec<String>) {
        let seen = self.seen.lock().unwrap();
        let paths: Vec<&str> = seen[from..].iter().filter(|(m, ..)| m == "GET").map(|(_, p, ..)| p.as_str()).collect();
        (paths.iter().filter(|p| **p == "/v1/sessions").count(), paths.iter().filter_map(|p| p.strip_prefix("/v1/sessions/")).map(str::to_string).collect())
    }

    fn asked(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

/// `gruntas machines` reads a page of the listing for each hundred sessions
/// and at most `SURVEY_INDEXES` indexes a machine, however many sessions
/// there are; every row counted is verified, and a forged one, though the
/// newest and naming a machine and an address for it, is not.
#[test]
fn machines_costs_a_bounded_number_of_calls_and_counts_no_forged_row() {
    let w = world();
    let [alpha, bravo, charlie] = &w.machines;
    let api = client(&w.url, bravo);
    let survey = || {
        let from = w.asked();
        let s = hosts::survey(&api, &w.keys(), &w.chain).unwrap();
        let (pages, read) = w.session_calls(from);
        let got = hosts::hosts(&s.listed, &[], &w.chain, &bravo.id(), None);
        let rows: Vec<_> = got.iter().map(|h| (h.name.clone(), h.sessions, h.tailnet.as_ref().map(|t| t.name.clone()))).collect();
        (rows, pages, read, s.more)
    };
    let row = |name: &str, n: usize, node: Option<&str>| (name.to_string(), n, node.map(String::from));
    let most = hosts::SURVEY_INDEXES * w.machines.len();

    // Charlie never had a tailnet node to keep: no more than the most is
    // read to find that out.
    for n in 0..20 {
        let m = &w.machines[n % 3];
        w.session(n, m, m, (n % 3 != 2).then_some("node"));
    }
    let (rows, pages, few, more) = survey();
    assert_eq!(rows, [row("alpha", 7, Some("node")), row("bravo", 7, Some("node")), row("charlie", 6, None)]);
    assert!(pages == 1 && few.len() <= most && !more, "{pages} pages, {few:?}");

    for n in 20..320 {
        let m = &w.machines[n % 3];
        w.session(n, m, m, (n % 3 != 2).then_some("node"));
    }
    let stranger = Machine::new("stranger");
    w.session(400, &stranger, alpha, Some("evil"));
    // Signed by no one the list held, under a listed machine's name.
    let (id, raw) = (session_id(401), gruntas_client::sync::uuid(&session_id(401)));
    let wrapped = e2e::seal_session_key(&SessionKey::generate(), &raw, &w.keys(), w.chain.generation()).unwrap();
    let forged = session_record::sign(&raw, &wrapped, session_record::SEAL_USER, &w.user, &stranger.signing).unwrap();
    api.put_sync_session(&id, &hex(&wrapped), Some((&hex(&forged), &charlie.id())), None, None).unwrap();
    let (rows, pages, many, more) = survey();
    assert_eq!(rows, [row("alpha", 107, Some("node")), row("bravo", 107, Some("node")), row("charlie", 106, None)]);
    assert_eq!((pages, many.len(), more), (4, few.len(), false), "a page a hundred sessions, and no more indexes than with twenty: {many:?}");
    assert!(!many.contains(&session_id(400)) && !many.contains(&id), "a row that does not verify is not even asked for");
    println!("machines: {} calls for 322 sessions", pages + many.len());

    // Bounded in pages too, and it says there are more.
    let (rows, more) = store::rows(&api, &w.keys(), &w.chain, 2).unwrap();
    assert!(rows.len() == 198 && more, "{} rows", rows.len());
}

/// `list` still reads every index, `FETCH` at a time at most: in the
/// listing's order, one it can't open counted.
#[test]
fn a_listing_reads_its_indexes_a_few_at_a_time_in_order() {
    let w = world();
    let alpha = &w.machines[0];
    for n in 0..30 {
        w.session(n, alpha, alpha, None);
    }
    w.session(30, &Machine::new("stranger"), alpha, None);
    let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (n, p) = (now.clone(), peak.clone());
    w.rule(move |_, path| {
        if path.starts_with("/v1/sessions/") {
            p.fetch_max(n.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // The earlier in a group, the later it answers.
            let at = usize::from_str_radix(&path[path.len() - 2..], 16).unwrap();
            std::thread::sleep(Duration::from_millis(10 + 5 * (at as u64 % 8)));
            n.fetch_sub(1, Ordering::SeqCst);
        }
        None
    });
    let (listed, unreadable) = store::list(&client(&w.url, alpha), &w.keys(), &w.chain).unwrap();
    assert_eq!(listed.iter().map(|l| l.index.title.clone()).collect::<Vec<_>>(), (0..30).rev().map(|n| format!("session {n}")).collect::<Vec<_>>(), "most recently written first");
    assert_eq!(unreadable, 1);
    let peak = peak.load(Ordering::SeqCst);
    assert!((2..=8).contains(&peak), "{peak} at once");
}

/// A call that fails part-way is the listing's error, and nothing past its
/// group is asked; a limit is waited out by every call, not asked again
/// meanwhile, and the listing is whole.
#[test]
fn a_listing_stops_at_an_error_and_waits_out_a_limit() {
    let w = world();
    let alpha = &w.machines[0];
    for n in 0..30 {
        w.session(n, alpha, alpha, None);
    }
    let api = client(&w.url, alpha);
    // The tenth listed.
    let tenth = session_id(20);
    let bad = tenth.clone();
    w.rule(move |_, path| path.ends_with(&bad).then_some((403, "device_revoked", 0)));
    let from = w.asked();
    assert_eq!(store::list(&api, &w.keys(), &w.chain).unwrap_err().code(), "device_revoked");
    assert_eq!(w.session_calls(from).1.len(), 16, "its group and the one before");

    let limited: Arc<Mutex<Option<Instant>>> = Arc::default();
    let first = limited.clone();
    w.rule(move |_, path| {
        let mut first = first.lock().unwrap();
        (path.ends_with(&tenth) && first.is_none()).then(|| {
            *first = Some(Instant::now());
            (429, "too_many_requests", 2)
        })
    });
    let from = w.asked();
    let (listed, unreadable) = store::list(&api, &w.keys(), &w.chain).unwrap();
    assert_eq!((listed.len(), unreadable), (30, 0));
    let at = limited.lock().unwrap().unwrap();
    assert_eq!(w.session_calls(from).1.len(), 31, "the refused one asked once more");
    // Those under way with it apart, nothing before the Retry-After.
    let early = w.seen.lock().unwrap()[from..].iter().filter(|(.., t)| (Duration::from_millis(500)..Duration::from_millis(1_900)).contains(&t.saturating_duration_since(at))).count();
    assert_eq!(early, 0);
}

/// This machine's days, as a test sets them.
struct Days(Vec<Day>);

impl Source for Days {
    fn days(&self, _: &str) -> Result<Vec<Day>, String> {
        Ok(self.0.clone())
    }
    fn today(&self) -> String {
        "2026-12-12".into()
    }
}

fn task(id: &str, said: usize) -> Task {
    let now = jiff::Timestamp::now().to_string();
    let mut t = Task { id: id.into(), status: TaskStatus { state: TaskState::Working, message: Some(Message::text(format!("m-{said}"), format!("step {said}"))), timestamp: now }, history: Vec::new(), metadata: TaskMetadata::default() };
    t.metadata.gruntas.health = Some(Field::harness(Health::Serving));
    t
}

/// The store's whole snapshot, by id.
fn stored(api: &Client) -> BTreeMap<String, Stored> {
    let (mut since, mut out) = (0, BTreeMap::new());
    loop {
        let page = api.state_feed(since, Duration::ZERO).unwrap();
        out.extend(page.records.into_iter().map(|r| (r.id.clone(), r)));
        if !page.more {
            return out;
        }
        since = page.next;
    }
}

/// Each of `ids` taken by the store once among `wrote`.
fn each_once(ids: &BTreeSet<String>, wrote: &[Call]) {
    for id in ids {
        assert_eq!(wrote.iter().filter(|(_, p, s, _)| *s < 300 && p.ends_with(id)).count(), 1, "each written once under the new generation");
    }
}

/// What `reading` shows session `s-2` of machine `device` to have said, its
/// head finding nothing amiss.
fn shown(reading: &status_store::Reading, device: &str) -> Option<String> {
    let m = reading.machines.iter().find(|m| m.device == device).expect("alpha is read");
    assert!(m.reports.is_empty(), "{:?}", m.reports);
    m.board.as_ref().unwrap().tasks.iter().find(|t| t.id == "s-2").and_then(|t| t.status.message.as_ref()).map(|m| m.summary().to_string())
}

/// A key rotation with 300 ledger records, while something else with this
/// machine's key has spent the minute: one write is refused, nothing goes
/// until the Retry-After has passed, and then the ledger is sealed again
/// over the next minutes, each record once, a machine's session changing
/// all the while and shown within seconds, its head going with every
/// refresh and naming nothing the store has not. A conflict part-way, for
/// which the store is read again, loses no place. The limit is said once,
/// and that it caught up once.
#[test]
fn a_reseal_past_the_registrys_limit_converges_and_never_holds_up_what_people_see() {
    let w = world();
    let alpha = &w.machines[0];
    let api = Arc::new(client(&w.url, alpha));
    let days: Vec<Day> = (0..300).map(|n| Day { project: Some(format!("github.com/acme/app{}", n / 40)), day: format!("2026-{}-{:02}", if n % 40 < 28 { 11 } else { 12 }, if n % 40 < 28 { n % 40 + 1 } else { n % 40 - 27 }), activity: Activity { sessions: 1, turns: 2, active_minutes: 3 }, cost: Vec::new() }).collect();
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let said = lines.clone();
    let mut publisher = Publisher::signed_by(&alpha.signing).with_ledger(Box::new(Days(days))).saying(move |l| said.lock().unwrap().push(l));
    let mut a = Announcer { api: api.clone(), keys: w.keys(), chain: w.chain.clone(), device: alpha.device.id() };
    let board = |tasks: Vec<Task>| Board { device: alpha.id(), published_at: jiff::Timestamp::now().to_string(), sessions: tasks.iter().map(|t| t.id.clone()).collect(), tasks, load_history: Vec::new() };
    // A second on, by both clocks.
    let mut at = Instant::now();
    let mut second = |publisher: &mut Publisher, a: &Announcer, tasks: Vec<Task>, refresh: bool| {
        at += Duration::from_secs(1);
        w.shift.fetch_add(1_000, Ordering::SeqCst);
        if refresh {
            publisher.refreshed();
        }
        publisher.tick(&board(tasks), a, at);
    };
    let ledger = |s: &BTreeMap<String, Stored>| s.values().filter(|r| r.kind == WireKind::Ledger).cloned().collect::<Vec<_>>();
    for n in 0..900 {
        second(&mut publisher, &a, vec![task("s-1", 0)], n % 10 == 0);
        if n % 60 == 59 && ledger(&stored(&api)).len() == 300 {
            break;
        }
    }
    assert_eq!(ledger(&stored(&api)).len(), 300, "all there under the first generation");
    assert!(lines.lock().unwrap().is_empty(), "keeping to the limit is nothing to say: {lines:?}");

    let cache = std::env::temp_dir().join(format!("gruntas-registry-calls-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&cache);
    let reader = client(&w.url, &w.machines[1]);
    let read = |chain: &Chain, keys: &UserKeys| status_store::read(&status_store::Reader { api: &reader, keys, chain, cache: Some(&cache) }).unwrap();
    let active = |r: &status_store::Reading| r.ledger.iter().map(|l| ((format!("{:?}", l.record.project), l.record.day.clone()), l.record.written_at.clone())).collect::<BTreeMap<_, _>>();
    let before = active(&read(&w.chain, &w.keys()));
    assert_eq!(before.len(), 300);

    // Charlie is removed: generation 2.
    let (chain, rotated) = w.chain.batch(&w.user, vec![Change::Remove(w.machines[2].subject())], alpha.device.id(), &alpha.signing, T0 + 2).unwrap();
    assert_eq!(chain.generation(), 2);
    a.keys = UserKeys::new(rotated.newest.clone(), rotated.links.clone()).unwrap();
    a.chain = chain.clone();
    w.shift.fetch_add(120_000, Ordering::SeqCst);
    for n in 0..115 {
        assert_eq!(api.remove_state_record(&format!("{n:064x}"), 1).unwrap_err().status, 404);
    }
    let from = w.asked();
    let keys = UserKeys::new(rotated.newest.clone(), rotated.links.clone()).unwrap();
    let writes = |from: usize| w.seen.lock().unwrap()[from..].iter().filter(|(m, p, ..)| m != "GET" && p.contains("/state/records/")).cloned().collect::<Vec<_>>();
    let (mut tasks, mut changed, mut slowest, mut converged) = (0, None::<usize>, 0, None);
    for n in 0..1_200 {
        if n % 15 == 0 && changed.is_none() {
            (tasks, changed) = (tasks + 1, Some(n));
        }
        second(&mut publisher, &a, vec![task("s-1", 0), task("s-2", tasks)], n % 10 == 0);
        // The first minute is the other writer's.
        if n < 62 {
            assert!(writes(from).iter().filter(|(.., s, _)| *s == 429).count() <= 1, "nothing until the Retry-After has passed");
            continue;
        }
        if n == 200 {
            let once = AtomicUsize::new(0);
            w.rule(move |m, p| (m == "PUT" && p.contains("/state/records/") && once.fetch_add(1, Ordering::SeqCst) == 0).then_some((409, "record_conflict", 0)));
        }
        if changed.is_none() && n % 20 != 0 {
            continue;
        }
        let shown = shown(&read(&chain, &keys), &alpha.id());
        if let Some(since) = changed.filter(|_| shown == Some(format!("step {tasks}"))) {
            if since >= 62 {
                slowest = slowest.max(n - since);
            }
            changed = None;
        }
        if n % 20 == 0 && ledger(&stored(&api)).iter().all(|r| e2e::person_generation(&r.sealed).unwrap() == 2) {
            converged = Some(n);
            break;
        }
    }
    let converged = converged.expect("the ledger is sealed again within 20 minutes");
    second(&mut publisher, &a, vec![task("s-1", 0), task("s-2", tasks)], true);
    assert_eq!(active(&read(&chain, &keys)), before, "a reseal moves no day's last activity");
    let _ = std::fs::remove_file(&cache);
    let wrote = writes(from);
    let refused = wrote.iter().filter(|(.., s, _)| *s == 429).count();
    println!("reseal: {converged} s, {} writes, {refused} refused, a change shown within {slowest} s", wrote.len());
    assert!((1..=3).contains(&refused), "{refused} refused");
    assert!(slowest <= 7, "a change took {slowest} s to show");
    let ids: BTreeSet<String> = ledger(&stored(&api)).into_iter().map(|r| r.id).collect();
    assert_eq!(ids.len(), 300);
    each_once(&ids, &wrote);
    // The conflict made here is said too, as any is.
    let lines: Vec<String> = lines.lock().unwrap().iter().filter(|l| !l.contains("record_conflict")).cloned().collect();
    assert!(lines.len() == 2 && lines[0].contains("too_many_requests") && lines[1].contains("caught up"), "{lines:?}");
}
