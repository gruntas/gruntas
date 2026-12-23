//! The god agent's questions against the stand-in registry (GA01, D3, D8):
//! the phone asks the host a `read`, the host answers with a page too big
//! for the 4 KB answer, which goes in the command's answer record and is
//! read back by `god::ask`; and a host older than the command refuses it
//! `unknown_command`, which `ask` says as "that machine needs updating".

use gruntas_api::Client;
use gruntas_api::sync::ListPost;
use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
use gruntas_client::e2e::{DeviceId, DeviceKey, DeviceSigner, SigningKey, hex};
use gruntas_client::host_command::{self, HostAnswer, HostCommand, TranscriptPage};
use gruntas_client::user_key::{UserKey, UserKeys};
use gruntas_harness::sync::announce::Announcer;
use gruntas_harness::sync::god;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

const T0: u64 = 1_790_000_000;
const SESSION: &str = "01a0ec7b-0000-7000-8000-0000000000a1";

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
            key: format!("krowk_sk_god#{name}"),
        }
    }

    fn signing(&self) -> SigningKey {
        SigningKey::from_secret(&self.signing).unwrap()
    }

    fn subject(&self, name: &str) -> Subject {
        Subject {
            kind: Kind::Device,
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

    fn announcer(&self, url: &str, chain: &Chain, user: &UserKey) -> Announcer {
        Announcer {
            api: Arc::new(self.client(url)),
            keys: UserKeys::new(user.clone(), []).unwrap(),
            chain: chain.clone(),
            device: self.device.id(),
        }
    }
}

/// The stand-in, and the host and phone on the person's list.
fn person() -> (gruntas_devregistry::Running, Announcer, Announcer) {
    let registry = gruntas_devregistry::start(
        TcpListener::bind("127.0.0.1:0").unwrap(),
        gruntas_devregistry::Config::default(),
    )
    .unwrap();
    let url = format!("{}/v1", registry.url());
    let (host, phone) = (Machine::new("host"), Machine::new("phone"));
    let (chain, start) = Chain::start(host.subject("host"), &host.signing(), None, T0).unwrap();
    let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
        b.iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect()
    };
    let init = ListPost {
        entries: entries(&start.entries),
        links: Vec::new(),
        wraps: vec![(
            host.device.id().to_string(),
            hex(&start.newest.wrap_to(&host.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).init_device_list(&init).unwrap();
    let (chain, added) = chain
        .batch(
            &start.newest,
            vec![Change::Add(phone.subject("phone"))],
            host.device.id(),
            &host.signing(),
            T0 + 1,
        )
        .unwrap();
    let append = ListPost {
        entries: entries(&added.entries),
        links: Vec::new(),
        wraps: vec![(
            phone.device.id().to_string(),
            hex(&added.newest.wrap_to(&phone.device.public()).unwrap()),
        )],
        start_over: false,
    };
    host.client(&url).append_device_list(&append).unwrap();
    phone.client(&url).claim_key_device().unwrap();
    let (h, p) = (
        host.announcer(&url, &chain, &added.newest),
        phone.announcer(&url, &chain, &added.newest),
    );
    (registry, h, p)
}

/// The host's side: each command delivered in a refresh opened and given
/// `reply`'s answer, through the answer record when it does not fit.
fn serve(host: Announcer, reply: fn(HostCommand) -> HostAnswer) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for _ in 0..200 {
            if let Some(c) = host
                .api
                .put_presence(b"announcement", 30)
                .unwrap()
                .commands
                .into_iter()
                .next()
            {
                let from = DeviceId::parse(&c.from).unwrap();
                let command = host_command::open_command(
                    &c.sealed,
                    &c.id,
                    &from,
                    &host.device,
                    &host.keys,
                    &host.chain,
                    gruntas_client::remote::Remote::Steer,
                )
                .unwrap();
                let answer = command.map_or_else(|refused| refused, reply);
                let (sealed, record) = host_command::seal_answer_or_record(
                    &answer,
                    &c.id,
                    &host.device,
                    &from,
                    &host.keys,
                    host.chain.generation(),
                )
                .unwrap();
                if let Some(record) = record {
                    host.api.put_answer_record(&c.id, &record).unwrap();
                }
                host.api.answer_host_command(&c.id, &sealed).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })
}

fn page(c: HostCommand) -> HostAnswer {
    let HostCommand::Read { session, .. } = c else {
        panic!("not a read: {c:?}")
    };
    HostAnswer::Page(TranscriptPage {
        session,
        text: "ä line of the transcript\n".repeat(500),
        next: Some("before:4096".into()),
    })
}

/// An older host's refusal of a command it does not know.
fn outdated(_: HostCommand) -> HostAnswer {
    HostAnswer::refused(
        "unknown_command",
        "this host does not know the command \"read\" — upgrade gruntas on it",
    )
}

#[test]
fn ga01_a_page_too_big_for_an_answer_comes_back_through_the_answer_record() {
    let (_registry, host, phone) = person();
    let to = host.device;
    let served = serve(host, page);
    let read = HostCommand::Read {
        session: SESSION.into(),
        page: None,
    };
    let answer = god::ask(&phone, &to, "host", &read, Duration::from_secs(10)).unwrap();
    served.join().unwrap();
    let HostAnswer::Page(p) = answer else {
        panic!("{answer:?}")
    };
    assert!(p.text.len() > host_command::MAX_ANSWER, "{}", p.text.len());
    assert_eq!(
        (p.session.as_str(), p.next.as_deref()),
        (SESSION, Some("before:4096"))
    );
}

#[test]
fn ga01_an_older_hosts_unknown_command_reads_as_needs_updating() {
    let (_registry, host, phone) = person();
    let to = host.device;
    let served = serve(host, outdated);
    let e = god::ask(
        &phone,
        &to,
        "host",
        &HostCommand::Changes {
            since: "2026-11-24T10:00:00Z".into(),
        },
        Duration::from_secs(10),
    )
    .unwrap_err();
    served.join().unwrap();
    assert_eq!(e.0, "host_outdated");
    assert!(e.1.contains(host_command::NEEDS_UPDATING), "{}", e.1);
}

/// LD04 (lists-and-decisions D8–D10): a phone's agent answers a decision
/// the host owns. The host's daemon takes the person from its own registry
/// key and the device from the command's authenticated sender, never from
/// what the origin says; the first answer wins there, the same one again
/// succeeds, a different one is refused naming it; under `decide: children`
/// an unrelated agent is refused, naming the setting.
#[test]
fn ld04_an_answer_from_another_machine_lands_once_within_the_decide_setting() {
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::lists::{Choice, DecisionState, NewDecision};
    use gruntas_client::protocol::{Origin, OriginKind};
    use gruntas_harness::daemon::lists::{Claim, Store};
    const ANSWERER: &str = "01a0ec7b-0000-7000-8000-0000000000c1";
    let (d1, d2) = (
        "0190f3c2-0000-4000-8000-0000000000d1",
        "0190f3c2-0000-4000-8000-0000000000d2",
    );
    let home = std::env::temp_dir().join(format!("gruntas-god-decide-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let (dir, sessions) = (home.join("daemon"), home.join("sessions"));
    std::fs::create_dir_all(&dir).unwrap();
    let now = jiff::Timestamp::now();
    Store::update(&dir, now, |s| {
        s.put(
            "github.com/acme/app",
            "train",
            Claim {
                title: "Train".into(),
                holder: SESSION.into(),
                ..Claim::default()
            },
            now,
        )?;
        for (id, key) in [(d1, "store"), (d2, "name")] {
            let ask = NewDecision {
                key: key.into(),
                question: "Which?".into(),
                options: vec!["json".into(), "sqlite".into()],
                ..NewDecision::default()
            };
            s.ask("github.com/acme/app", "train", ask, SESSION, now, || {
                id.into()
            })?;
        }
        Ok(())
    })
    .unwrap()
    .unwrap();

    let (_registry, host, phone) = person();
    let (to, phone_device) = (host.device, phone.device);
    let user = host.api.user_id().unwrap();
    let served = {
        let (dir, sessions) = (dir.clone(), sessions.clone());
        std::thread::spawn(move || {
            let mut answered = 0;
            for _ in 0..400 {
                for c in host.api.put_presence(b"announcement", 30).unwrap().commands {
                    let from = DeviceId::parse(&c.from).unwrap();
                    let answer = match host_command::open_command(
                        &c.sealed,
                        &c.id,
                        &from,
                        &host.device,
                        &host.keys,
                        &host.chain,
                        gruntas_client::remote::Remote::Steer,
                    )
                    .unwrap()
                    {
                        Ok(HostCommand::Decide(r)) => match gruntas_harness::sync::lists::answer(
                            &dir,
                            &sessions,
                            &host.api.user_id().unwrap(),
                            &from.to_string(),
                            &r,
                            jiff::Timestamp::now(),
                        )
                        .unwrap()
                        {
                            Ok(d) => HostAnswer::Decided(Box::new(d)),
                            Err(r) => HostAnswer::refused(r.code(), r.to_string()),
                        },
                        Ok(other) => panic!("not a decide: {other:?}"),
                        Err(refused) => refused,
                    };
                    let (sealed, _) = host_command::seal_answer_or_record(
                        &answer,
                        &c.id,
                        &host.device,
                        &from,
                        &host.keys,
                        host.chain.generation(),
                    )
                    .unwrap();
                    host.api.answer_host_command(&c.id, &sealed).unwrap();
                    answered += 1;
                }
                if answered == 4 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("only {answered} decides came");
        })
    };
    let decide = |decision: &str, option: &str| {
        let origin = Origin {
            role: None,
            kind: OriginKind::Agent,
            session_id: Some(ANSWERER.into()),
            device: Some("the host itself".into()),
            attendance: None,
            via: Some("chat".into()),
        };
        let c = HostCommand::Decide(DecideRequest {
            decision: decision.into(),
            choice: Choice::Option(option.into()),
            origin,
            approval: None,
        });
        god::ask(&phone, &to, "host", &c, Duration::from_secs(20)).unwrap()
    };

    let HostAnswer::Decided(d) = decide(d1, "b") else {
        panic!("not decided")
    };
    assert_eq!(d.state, DecisionState::Answered);
    let by = &d.answer.as_ref().unwrap().by;
    assert_eq!(
        (
            by.user.as_str(),
            by.device.as_str(),
            by.kind,
            by.session.as_deref(),
            by.via.as_deref()
        ),
        (
            user.as_str(),
            phone_device.to_string().as_str(),
            OriginKind::Agent,
            Some(ANSWERER),
            Some("chat")
        )
    );
    assert!(
        matches!(decide(d1, "b"), HostAnswer::Decided(again) if again.answer == d.answer),
        "the same answer again succeeds"
    );
    let refused = decide(d1, "a");
    assert!(
        matches!(&refused, HostAnswer::Refused { code, message } if code == "already_answered" && message.contains("option \"b\"")),
        "{refused:?}"
    );
    std::fs::write(
        home.join(gruntas_api::home::CONFIG),
        r#"{"decide":"children"}"#,
    )
    .unwrap();
    let refused = decide(d2, "a");
    assert!(
        matches!(&refused, HostAnswer::Refused { code, message } if code == "not_permitted" && message.contains("decide setting is children") && message.contains("gruntas config set decide")),
        "{refused:?}"
    );
    served.join().unwrap();
    assert_eq!(
        Store::load(&dir, jiff::Timestamp::now())
            .unwrap()
            .decision(d2)
            .unwrap()
            .state,
        DecisionState::Open
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// LD05 (lists-and-decisions R-CHG-1): a phone's agent asks the host what
/// changed since a time before its lists' events, and gets each once, with
/// its list's key and title, through the host's sealed answer; asked again
/// from that answer's `at`, nothing.
#[test]
fn ld05_list_events_reach_another_machine_once() {
    use gruntas_client::host_command::ListEvent;
    use gruntas_client::lists::{ListState, NewDecision};
    use gruntas_harness::daemon::lists::{Claim, Store};
    use gruntas_harness::sync::god::changes::{Watch, since_in};
    let dir = std::env::temp_dir().join(format!("gruntas-god-changes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let t0: jiff::Timestamp = "2026-11-28T10:00:00Z".parse().unwrap();
    let mut watch = Watch::default();
    watch.observe(&dir, &[], t0);
    let t1 = t0 + jiff::SignedDuration::from_secs(5);
    Store::update(&dir, t1, |s| {
        s.put(
            "github.com/acme/app",
            "train",
            Claim {
                title: "Train".into(),
                holder: SESSION.into(),
                ..Claim::default()
            },
            t1,
        )?;
        let ask = NewDecision {
            key: "store".into(),
            question: "Which?".into(),
            options: vec!["json".into(), "sqlite".into()],
            ..NewDecision::default()
        };
        s.ask("github.com/acme/app", "train", ask, SESSION, t1, || {
            "dec-1".into()
        })?;
        s.set_state("github.com/acme/app", "train", ListState::Failed, t1)
            .map(|_| ())
    })
    .unwrap()
    .unwrap();
    watch.observe(&dir, &[], t1);

    let (_registry, host, phone) = person();
    let to = host.device;
    let served = {
        let dir = dir.clone();
        std::thread::spawn(move || {
            let mut answered = 0;
            for _ in 0..400 {
                for c in host.api.put_presence(b"announcement", 30).unwrap().commands {
                    let from = DeviceId::parse(&c.from).unwrap();
                    let answer = match host_command::open_command(
                        &c.sealed,
                        &c.id,
                        &from,
                        &host.device,
                        &host.keys,
                        &host.chain,
                        gruntas_client::remote::Remote::Steer,
                    )
                    .unwrap()
                    {
                        Ok(HostCommand::Changes { since }) => {
                            HostAnswer::Changes(since_in(&dir, &since))
                        }
                        Ok(other) => panic!("not a changes: {other:?}"),
                        Err(refused) => refused,
                    };
                    let (sealed, _) = host_command::seal_answer_or_record(
                        &answer,
                        &c.id,
                        &host.device,
                        &from,
                        &host.keys,
                        host.chain.generation(),
                    )
                    .unwrap();
                    host.api.answer_host_command(&c.id, &sealed).unwrap();
                    answered += 1;
                }
                if answered == 2 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("only {answered} changes came");
        })
    };
    let ask = |since: &str| match god::ask(
        &phone,
        &to,
        "host",
        &HostCommand::Changes {
            since: since.into(),
        },
        Duration::from_secs(20),
    )
    .unwrap()
    {
        HostAnswer::Changes(c) => c,
        other => panic!("{other:?}"),
    };
    let first = ask("2026-11-28T09:00:00Z");
    let said: Vec<(ListEvent, &str, &str, Option<&str>)> = first
        .changes
        .iter()
        .filter_map(|c| c.list.as_ref())
        .map(|l| {
            (
                l.event,
                l.key.as_str(),
                l.title.as_str(),
                l.decision.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            (ListEvent::DecisionOpened, "train", "Train", Some("dec-1")),
            (ListEvent::ListFailed, "train", "Train", None)
        ]
    );
    assert!(ask(&first.at).changes.is_empty(), "each event once");
    served.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
