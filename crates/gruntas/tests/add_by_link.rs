//! Adding a machine by link (Onboarding 2 spec, list B): the slice tests
//! and the hostile-registry cases (R-ONB2-19) that list B's tickets make
//! pass, landed pending by B01 against its contract
//! (`gruntas_core::add_machine`). Each ticket un-skips its own and fills in
//! the body; B11 leaves none pending. The browser's slices (B06–B09) are
//! pending in `web/keys/test/add.test.mjs`.

#![cfg(all(feature = "harness", unix))]
#![allow(clippy::panic)]

#[path = "common/plugins.rs"]
mod plugins;
#[path = "common/pty.rs"]
mod pty;
#[path = "add_by_link/world.rs"]
mod world;

use gruntas_api::sync::DeliveredCommand;
use gruntas_client::add_machine::{AddMachine, Claim, Order};
use gruntas_client::approval::ApprovalKey;
use gruntas_client::device_chain::{Change, Subject};
use gruntas_client::pairing::PairingCode;
use gruntas_harness::sync::add_link;

// ------------------------------------------------- B03: the adding machine

/// R-ONB2-12, D7 steps 4–6: on the stand-in, the browser's order reaches a
/// machine, which judges it, claims it, pairs with B's code and signs B on
/// under its final name (a clash takes `-2`), and approves B's keyless
/// sign-in, which B then collects.
#[test]
fn b03_an_approved_request_adds_b_and_approves_its_sign_in() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = w.new_machine("laptop", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    let joined = joining.join().unwrap().unwrap();
    assert_eq!(joined.name, "laptop-2", "signed on under its final name");
    assert!(
        w.listed()
            .iter()
            .any(|(id, name)| *id == b.id() && name == "laptop-2"),
        "B is on the list: {:?}",
        w.listed()
    );
    assert!(
        !b.collect(&w.url).is_empty(),
        "B's sign-in was approved, and B collects its key"
    );
}

/// D9: a forged, expired or unpinned approval, or one at `remote off` or
/// under lock mode, adds nothing, opens no pairing and approves no
/// sign-in.
#[test]
fn b03_a_forged_expired_or_unpinned_approval_does_nothing() {
    let w = world::World::new(world::Pinned::Yes);
    let refused = |w: &world::World,
                   b: &world::NewMachine,
                   act: &AddMachine,
                   approval: &gruntas_client::approval::Approval,
                   code: &str| {
        // A server of its own each time: it takes up, again, the orders
        // before, which are refused as they were, and this one last.
        let host = w.host(0);
        let ids = w.order(act, approval, &b.code, &[0]);
        w.deliver(0, &host);
        assert_eq!(world::outcome_of(&host, &ids[0]), code);
        assert!(
            !w.listed().iter().any(|(id, _)| *id == b.id()),
            "nothing added"
        );
        assert_eq!(
            b.pairing(&w.url).unwrap_err().code(),
            "no_pairing",
            "no pairing opened"
        );
        assert!(b.collect_now(&w.url).is_none(), "no sign-in approved");
    };
    // Forged: the act changed after it was signed.
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let mut forged = act.clone();
    forged.name = "evil".into();
    refused(&w, &b, &forged, &w.sign(&act), "approval_invalid");
    // Signed by a key no browser published.
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let stranger = gruntas_client::approval::ApprovalKey::from_seed(&[3; 32]).unwrap();
    refused(
        &w,
        &b,
        &act,
        &act.approve(&stranger).unwrap(),
        "approval_not_pinned",
    );
    // Expired.
    let b = w.new_machine("studio", "macOS");
    let mut act = w.approve(&b);
    act.expires = (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(5)).to_string();
    refused(&w, &b, &act, &w.sign(&act), "expired");
    // `remote off` here.
    w.set_remote(0, "off");
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    refused(&w, &b, &act, &w.sign(&act), "remote_off");
    w.set_remote(0, "steer");
    // Lock mode, set at another machine's terminal.
    w.lock(1);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    refused(&w, &b, &act, &w.sign(&act), "locked");
    // Unpinned: a person whose machines pinned no key.
    let w = world::World::new(world::Pinned::No);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    refused(&w, &b, &act, &w.sign(&act), "approval_not_pinned");
}

/// The security review: an order refused for what this machine had read so
/// far (no pin for its approver yet) is not remembered as handled, so
/// delivered again once the pin has travelled, the same machine, never
/// restarted, adds B.
#[test]
fn b03_an_order_refused_before_its_pin_arrived_is_judged_again() {
    let w = world::World::new(world::Pinned::No);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcomes(&host, 1), ["approval_not_pinned"]);
    w.pin(1, &w.approver, &w.person.clone());
    let joining = b.join(&w.url);
    w.deliver(0, &host);
    assert_eq!(
        world::outcomes(&host, 2),
        ["approval_not_pinned", "added"],
        "judged again"
    );
    joining.join().unwrap().unwrap();
    // Ended now: delivered again, it is not taken up a third time.
    w.deliver(0, &host);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(host.add_outcomes().len(), 2);
}

/// The production delivery path (`add_link::route`, which the presence
/// refresh calls): of what a refresh carries, the order reaches the add
/// and never the host's commands, which get the rest; once the order
/// ended it is answered, so it is not delivered again, while one refused
/// for what this machine had read so far still is.
#[test]
fn b03_a_refresh_hands_the_order_to_the_add_and_answers_it() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    // A host command beside it, from the browser: a ping.
    let (chain, keys) = w.list();
    let ping = world::uuid();
    let sealed = gruntas_client::host_command::seal_command(
        &gruntas_client::host_command::HostCommand::Ping { session: None },
        &ping,
        &w.browser.id(),
        &w.machines[0].id(),
        &keys,
        chain.generation(),
    )
    .unwrap();
    w.browser
        .client(&w.url)
        .send_host_command(&w.machines[0].id().to_string(), &ping, &sealed)
        .unwrap();
    let rest = w.deliver(0, &host);
    assert_eq!(
        rest.iter()
            .map(|d| d.id.to_ascii_lowercase())
            .collect::<Vec<_>>(),
        std::slice::from_ref(&ping),
        "the host's commands get the ping alone"
    );
    assert_eq!(world::outcome_of(&host, &ids[0]), "added");
    joining.join().unwrap().unwrap();
    world::until("the order answered", || {
        (!w.waiting(0).contains(&ids[0])).then_some(())
    });
    assert!(
        w.waiting(0).contains(&ping),
        "the ping, unanswered, is delivered still"
    );
    // Refused for a pin not yet read: left unanswered, delivered again.
    let w = world::World::new(world::Pinned::No);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "approval_not_pinned");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        w.waiting(0).contains(&ids[0]),
        "judged again at the next refresh"
    );
}

/// D7: both machines online open the order and claim it; the registry
/// keeps one claim, and B is added once.
#[test]
fn b03_two_online_machines_add_b_once() {
    let w = world::World::new(world::Pinned::Yes);
    let (a, c) = (w.host(0), w.host(1));
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0, 1]);
    std::thread::scope(|s| {
        s.spawn(|| w.deliver(0, &a));
        s.spawn(|| w.deliver(1, &c));
    });
    let mut both = [world::outcome(&a), world::outcome(&c)];
    both.sort();
    assert_eq!(both, ["added".to_string(), "elsewhere".to_string()]);
    joining.join().unwrap().unwrap();
    assert_eq!(
        w.listed().iter().filter(|(id, _)| *id == b.id()).count(),
        1,
        "added once"
    );
    // The contract (add_link_wire.json, pairing_open_link): only the kept
    // claim's machine opens the request's pairing, once.
    let codes: Vec<String> = (0..2)
        .map(|n| {
            w.machines[n]
                .client(&w.url)
                .open_link_pairing(&b.route)
                .unwrap_err()
                .code()
        })
        .collect();
    let mut codes = codes;
    codes.sort();
    assert_eq!(
        codes,
        ["not_found", "pairing_session_taken"],
        "the other machine opens nothing"
    );
}

/// B04 and B03 together, the one keyless channel end to end: the new
/// machine's real `gruntas setup` prints the link and waits; the browser
/// claims it and seals the order; the laptop's real add takes it, claims
/// it, pairs through B's mailbox with the link's code and approves B's
/// sign-in; and B says it joined, holding the user key and its own sign-in.
#[test]
fn b03_b04_bs_real_join_against_as_real_add() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = world::SetupHome::new("e2e");
    let mut t = pty::Pty::spawn(b.setup(&w.url), 100, 40);
    let link = b.link_on(&t);
    let fragment = gruntas_client::add_link::Fragment::parse(link.split_once('#').unwrap().1)
        .expect("the link's fragment reads");
    // The laptop is online before the click, as B's wait reads it.
    w.machines[0]
        .client(&w.url)
        .put_presence(b"host", 120)
        .unwrap();
    let act = w.approve_link(&fragment, "studio", world::os_name());
    w.order(&act, &w.sign(&act), &fragment.code.to_string(), &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added", "{}", t.text());
    t.wait_for("joined", world::WAIT)
        .unwrap_or_else(|| panic!("B never said it joined:\n{}", t.text()));
    let status = t.wait(world::WAIT).expect("setup ends once it joined");
    let text = t.text();
    assert_eq!(status.code(), Some(0), "{text}");
    assert!(
        text.contains("✓ Approved. 'laptop' is adding this machine…"),
        "{text}"
    );
    let b_id = b.keys().device().unwrap().unwrap().id();
    assert!(
        w.listed()
            .iter()
            .any(|(id, name)| *id == b_id && name == "studio"),
        "B is listed: {:?}",
        w.listed()
    );
    assert!(
        b.keys().user_keys().unwrap().is_some(),
        "B holds the user key"
    );
    assert!(b.signed_in(), "B collected its own sign-in");
}

/// D9: a pin one machine signed at its terminal travels in the
/// `approver_pins` record, sealed to the person, and another machine that
/// pinned nothing itself adds B on it.
#[test]
fn b03_pins_travel_to_every_machine() {
    let w = world::World::new(world::Pinned::Yes);
    let (chain, keys) = w.list();
    let record = gruntas_harness::sync::add_link::read_record(
        &w.machines[1].client(&w.url),
        &w.person,
        &keys,
    )
    .unwrap();
    let verified = record.verified(&w.person, &chain);
    assert_eq!(verified.pins.len(), 1);
    assert_eq!(
        verified.pins[0].machine,
        w.machines[0].id().to_string(),
        "the laptop's pin, read by the server"
    );
    assert!(
        gruntas_harness::sync::remote::pins(&w.adding(1).sessions).is_empty(),
        "the server pinned nothing at its terminal"
    );
    let host = w.host(1);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[1]);
    w.deliver(1, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
}

/// D9 (the batch 6 seam): a pin this machine signed at a browser's pairing,
/// kept in its config (`approverPins`) and not yet in the record, counts
/// here at once; the presence refresh publishes it, and the other machine
/// then adds on it too. A pin another machine signed, kept here, does not
/// count, and is never published by this one.
#[test]
fn b03_b06_a_pin_kept_from_a_pairing_counts_here_and_the_refresh_publishes_it() {
    use gruntas_client::add_machine::{self, AtTerminal, PinWitness, SIGNED_PINS_KEY};
    let w = world::World::new(world::Pinned::No);
    let (chain, keys) = w.list();
    let published =
        gruntas_client::approval::publish(&w.person, &w.browser.id(), &w.browser.sk(), &w.approver)
            .unwrap();
    let listed = gruntas_client::approval::ApprovalKeys::default()
        .with(published, &chain)
        .listed(&w.person, &chain)
        .remove(0);
    // The signature a pairing's pin carries is the terminal's: one message.
    let pin = |n: usize| {
        add_machine::pin(
            &w.person,
            &w.machines[n].id(),
            &w.machines[n].sk(),
            &listed,
            PinWitness::Terminal(AtTerminal::confirm(true, true, false).unwrap()),
        )
        .unwrap()
    };
    let keep = |n: usize, pins: Vec<add_machine::Pin>| {
        let config = w.adding(n).home.join(gruntas_api::home::CONFIG);
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
        raw[SIGNED_PINS_KEY] = serde_json::to_value(pins).unwrap();
        std::fs::write(&config, raw.to_string()).unwrap();
    };
    // The server keeps the laptop's pin: not its own, so it neither counts
    // there nor is published by it.
    keep(1, vec![pin(0)]);
    let server = w.host(1);
    server.learn_now(&w.adding(1)).unwrap();
    assert!(
        add_link::read_record(&w.machines[1].client(&w.url), &w.person, &keys)
            .unwrap()
            .pins
            .is_empty(),
        "the server published no pin of another's"
    );
    let refused = w.new_machine("early", "macOS");
    let act = w.approve(&refused);
    let early = w.order(&act, &w.sign(&act), &refused.code, &[1]).remove(0);
    w.deliver(1, &server);
    assert_eq!(
        world::outcome_of(&server, &early),
        "approval_not_pinned",
        "another machine's pin kept here counts only once it travels"
    );
    // The laptop keeps its own: it counts there, unpublished.
    keep(0, vec![pin(0)]);
    let laptop = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &laptop);
    assert_eq!(world::outcome(&laptop), "added");
    joining.join().unwrap().unwrap();
    // The refresh publishes it; the server, which pinned nothing, adds on it.
    laptop.learn_now(&w.adding(0)).unwrap();
    let (chain, keys) = w.list();
    let record = add_link::read_record(&w.machines[1].client(&w.url), &w.person, &keys)
        .unwrap()
        .verified(&w.person, &chain);
    assert_eq!(record.pins, vec![pin(0)], "the laptop's pin travelled");
    // The order it refused, delivered again, is judged again and taken.
    let server = w.host(1);
    let joining = refused.join(&w.url);
    w.deliver(1, &server);
    assert_eq!(world::outcome_of(&server, &early), "added");
    joining.join().unwrap().unwrap();
}

/// D9's main path, end to end (the batch 6 seam): a browser paired by a
/// real `gruntas machines add`, its pairing carrying its approval key,
/// approves an add with that key, and the machine that paired it adds B;
/// so does the person's other machine, which the pin travelled to.
#[test]
fn b03_b06_a_browser_paired_by_machines_add_approves_an_add_on_every_machine() {
    let w = world::World::new(world::Pinned::No);
    let approver = ApprovalKey::from_seed(&[9; 32]).unwrap();
    let (firefox, said) = w.pair_browser(0, "firefox", "Firefox", &approver);
    assert!(!said.contains("can't approve"), "{said}");
    w.publish_approval_keys(
        &firefox,
        &[(&w.browser, &w.approver), (&firefox, &approver)],
        2,
    );
    let (chain, keys) = w.list();
    let record = add_link::read_record(&w.machines[1].client(&w.url), &w.person, &keys)
        .unwrap()
        .verified(&w.person, &chain);
    assert_eq!(
        record.pins.len(),
        1,
        "`machines add` published the pin: {record:?}"
    );
    assert_eq!(
        (
            record.pins[0].machine.clone(),
            record.pins[0].device.clone()
        ),
        (w.machines[0].id().to_string(), firefox.id().to_string())
    );
    for n in [0, 1] {
        let host = w.host(n);
        let b = w.new_machine(["studio", "desk"][n], "macOS");
        let joining = b.join(&w.url);
        let act = w.approve_by(&firefox, &b);
        w.order_by(
            &firefox,
            &act,
            &act.approve(&approver).unwrap(),
            &b.code,
            &[n],
        );
        w.deliver(n, &host);
        assert_eq!(world::outcome(&host), "added", "machine {n}");
        joining.join().unwrap().unwrap();
        assert!(!b.collect(&w.url).is_empty(), "B collects its key");
    }
}

/// D9: the request is written to disk before B's hello is answered, so an
/// order delivered again after a failed pairing, or to the machine
/// restarted, opens no second pairing.
#[test]
fn b03_seen_is_durable_before_the_pairing() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host_waiting(0, std::time::Duration::from_secs(2));
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    // Once the pairing is open, and before B says anything, the request
    // is on disk.
    let opened = world::until("the pairing opened", || b.pairing(&w.url).ok());
    assert!(opened.joiner_message.is_empty());
    assert!(
        gruntas_harness::sync::add_link::Kept::read(&w.adding(0).home)
            .unwrap()
            .seen
            .contains(&act.request),
        "seen before the hello"
    );
    // B never answers: the pairing fails.
    assert_eq!(world::outcome(&host), "failed");
    // Replayed, as a hostile registry would (the order is answered), to the machine restarted.
    let restarted = w.host(0);
    w.replay(0, &restarted);
    assert_eq!(world::outcome(&restarted), "seen");
    assert!(
        b.pairing(&w.url).is_err_and(|e| e.code() == "pairing_gone"),
        "the one pairing ended, and no other opened"
    );
    assert!(!w.listed().iter().any(|(id, _)| *id == b.id()));
}

/// D9 judged again before the user key goes out: what changed while the
/// machine waited on B (`remote` turned off, lock mode taken, the
/// approving browser removed) stops the add after B's confirmation
/// checks, and nothing is added.
#[test]
fn b03_the_rule_is_judged_again_before_the_key_goes_out() {
    type Change = fn(&world::World);
    let changes: [(&str, Change); 3] = [
        ("remote off", |w| w.set_remote(0, "off")),
        ("lock mode", |w| w.lock(1)),
        ("browser removed", |w| w.remove(w.browser.id())),
    ];
    for (what, change) in changes {
        let w = world::World::new(world::Pinned::Yes);
        let host = w.host(0);
        let b = w.new_machine("studio", "macOS");
        let act = w.approve(&b);
        w.order(&act, &w.sign(&act), &b.code, &[0]);
        w.deliver(0, &host);
        // Taken and claimed: the pairing is open, waiting on B.
        world::until("the pairing opened", || b.pairing(&w.url).ok());
        change(&w);
        let joined = b.join(&w.url).join().unwrap();
        assert_eq!(
            world::outcome(&host),
            "failed",
            "{what}: stopped before the key went out"
        );
        assert!(joined.is_err(), "{what}: B got no reply");
        assert!(
            !w.listed().iter().any(|(id, _)| *id == b.id()),
            "{what}: B is not listed"
        );
        assert!(
            b.collect_now(&w.url).is_none(),
            "{what}: no sign-in approved"
        );
    }
}

/// OC01: A approves the sign-in for B's device alone; a sign-in the
/// registry swapped in is collected by nobody but B, so its maker gets no
/// key.
#[test]
fn b03_a_swapped_sign_in_is_not_approved() {
    let w = world::World::new(world::Pinned::Yes);
    let thief = w.new_machine("thief", "Linux");
    w.stand_in(
        "POST",
        &format!("/_pairing_links/hostile?sign_in={}", thief.sign_in),
    );
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    assert!(
        thief.collect_now(&w.url).is_none(),
        "the swapped sign-in gives its maker no key"
    );
    // The approval A posted names B's device, and the stand-in took it only
    // because it verified, under A's signing key, over exactly (the code,
    // B, the workspace, the expiry) (`enrol::verify_approval`): the
    // swapped sign-in reads as approved for B, not for its maker.
    let e = thief.collect_answer(&w.url).unwrap_err();
    assert_eq!(e.code(), "device_mismatch", "{e:?}");
    assert!(
        format!("{e:?}").contains(&format!("approved for device {}", b.id())),
        "{e:?}"
    );
    assert!(
        b.collect_now(&w.url).is_none(),
        "and B's own was not approved for anyone else either"
    );
}

/// The batch 6 seam: B listed and its sign-in not approved (here the
/// registry shows a sign-in that is no one's) is a failed add, never
/// `added`, as B says it was not added.
#[test]
fn b03_a_sign_in_not_approved_is_a_failed_add() {
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_pairing_links/hostile?sign_in=ABCD-EFGH");
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "failed");
    let _ = joining.join().unwrap();
    assert!(
        w.listed().iter().any(|(id, _)| *id == b.id()),
        "B is listed, so it can be removed"
    );
    assert!(
        b.collect_now(&w.url).is_none(),
        "B's sign-in was never approved"
    );
}

/// D10, CLI language D12: every other machine toasts the add, naming the
/// browser that approved it and the machine that added it, with the one
/// command that removes it; removing it rotates the user key away from it.
#[test]
fn b03_the_toast_shows_and_names_b_to_remove() {
    use gruntas_harness::sync::joins::Watcher;
    let w = world::World::new(world::Pinned::Yes);
    let shown: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let into = shown.clone();
    let mut watcher = Watcher::new(
        None,
        Box::new(move |l| into.lock().unwrap().push(l.to_string())),
    );
    let server = w.machines[1].client(&w.url);
    let (chain, keys) = w.list();
    watcher.look(&server, &keys, &chain, w.machines[1].id());
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    let (chain, keys) = w.list();
    world::until("the toast", || {
        watcher.look(&server, &keys, &chain, w.machines[1].id());
        (!shown.lock().unwrap().is_empty()).then_some(())
    });
    let toast = shown.lock().unwrap()[0].clone();
    assert_eq!(
        toast,
        "! studio joined · approved in Safari on laptop\n→ Not you? Remove it:\n    gruntas machines remove studio"
    );
    world::golden("toast-joined-by-link", &format!("{toast}\n"));
    // The command names B as the list does, and no other machine
    // (`gruntas machines remove` matches a name case-insensitively).
    let named = toast
        .lines()
        .last()
        .unwrap()
        .trim()
        .strip_prefix("gruntas machines remove ")
        .unwrap();
    let matching: Vec<_> = w
        .listed()
        .into_iter()
        .filter(|(_, n)| gruntas_client::device_chain::same_name(n, named))
        .collect();
    assert_eq!(
        matching.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [b.id()]
    );
    // The longest names: line 1 cut to 72 columns, the command whole or
    // the list (the screens lint holds the golden, onboarding_screens.rs).
    let long = gruntas_harness::sync::joins::link_toast(
        &"m".repeat(64),
        &"Chrome on a browser with a long name ".repeat(2),
        &"l".repeat(64),
    );
    world::golden("toast-joined-by-link-long-names", &format!("{long}\n"));
    // A removal of B, as `gruntas machines remove studio` posts it (the
    // list's rule, which its own tests drive): the key rotates, and no
    // wrap of the new one reaches it.
    let user = w.user();
    let added = chain
        .devices()
        .iter()
        .find(|d| d.id() == b.id())
        .unwrap()
        .clone();
    let (next, batch) = chain
        .batch(
            &user,
            vec![Change::Remove(Subject::of(&added))],
            w.machines[0].id(),
            &w.machines[0].sk(),
            world::now(),
        )
        .unwrap();
    assert_eq!(next.generation(), chain.generation() + 1, "the key rotates");
    assert!(
        !batch.wraps.iter().any(|(d, _)| *d == b.id()),
        "and is never wrapped to the removed machine"
    );
    assert!(!next.devices().iter().any(|d| d.id() == b.id()));
}

// ------------------------------------------------ B05: the browser's wasm
//
// Made pass by B06, which took B05 in, where the module's tests live:
// `crates/gruntas-wasm/tests/common/mod.rs` (`b05_the_add_act_signs_as_the_
// shared_vectors_say`, `b05_an_add_is_sealed_to_a_machine_only`), run
// natively and in WebAssembly (`make wasm-test`), and the allowlist,
// `crates/gruntas-wasm/tests/exports.rs` and `scripts/check_wasm.mjs`.

// ---------------------------------------------------- B04: the new machine
//
// B04's slice tests, and the hostile case B01 parked for it (a withheld
// request, order or chain), are in `new_machine_join.rs`.

// ------------------------------------------------------ B10: the agent path

/// A screen as its golden holds it: the link's random parts hidden.
fn b10_plain(text: &str) -> String {
    text.lines()
        .map(|l| match l.find("https://gruntas.com/add#") {
            Some(at) => format!("{}https://gruntas.com/add#<route>-<code>-<key>", &l[..at]),
            None => l.trim_end().to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// D13, R-ONB2-17: `ssh://user@host[:port]`, `user@host`, an ssh alias and
/// a Tailscale name each reach ssh as the host after `--`, a port as an
/// option, never in the host; an address carrying a shell's or ssh's
/// metacharacters is refused before ssh runs. (Each run stops at the host
/// key, never seen: nothing is installed.)
#[test]
fn b10_each_address_form_is_parsed() {
    let w = world::World::new(world::Pinned::Yes);
    let b = world::SetupHome::new("b10-forms");
    for (typed, host, port) in [
        ("ssh://ada@vps-3", "ada@vps-3", None),
        ("ssh://ada@vps-3:2222", "ada@vps-3", Some("2222")),
        ("ssh://[fd7a:115c::1]:22", "fd7a:115c::1", Some("22")),
        ("ada@vps-3", "ada@vps-3", None),
        ("build", "build", None),
        ("studio.tail1a2b.ts.net", "studio.tail1a2b.ts.net", None),
    ] {
        b.forget_ssh();
        let mut c = b.agent_on_a(&w.url, &["machines", "add", typed]);
        c.env("FAKE_SSH_UNKNOWN_HOST", "1");
        let out = c.output().unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "{typed}: {said}");
        assert!(said.contains("Nothing was installed"), "{typed}: {said}");
        let log = b.ssh_log();
        assert!(
            log.lines().any(|l| l == format!("host {host}")),
            "{typed}: {log}"
        );
        assert!(
            log.contains(&format!("-- {host} ")),
            "{typed}: the host after --: {log}"
        );
        match port {
            Some(p) => assert!(
                log.contains(&format!("option -o Port={p}")),
                "{typed}: {log}"
            ),
            None => assert!(!log.contains("Port="), "{typed}: {log}"),
        }
    }
    for typed in [
        "vps;touch pwned",
        "ada@vps$(touch pwned)",
        "`touch pwned`",
        "vps|sh",
        "ssh://ada@vps:22;id",
        "vps'x",
        "ssh://-oProxyCommand=touch@vps",
        "ada@vps:22",
        "-oProxyCommand=touch pwned",
    ] {
        b.forget_ssh();
        let out = b
            .agent_on_a(&w.url, &["machines", "add", "--", typed])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{typed}");
        assert!(b.ssh_log().is_empty(), "{typed}: ssh ran: {}", b.ssh_log());
    }
}

/// D13: an unattended agent's `machines add <host>` installs over its ssh
/// and prints the add link B's own setup opened, nothing more, and answers
/// `--json` in its schema; the person approves it, one of their machines
/// takes the approval and adds the host, which joins.
#[test]
fn b10_an_unattended_agent_gets_the_link() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = world::SetupHome::new("b10-link");
    // --json first: its schema, every field and no other.
    let out = b
        .agent_on_a(&w.url, &["machines", "add", "ssh://ada@studio", "--json"])
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Envelope {
        ok: bool,
        data: ByLink,
        summary: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct ByLink {
        host: String,
        address: String,
        version: String,
        state: String,
        link: String,
        expires_at: String,
    }
    let e: Envelope =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|err| panic!("{err}: {said}"));
    let d = e.data;
    assert_eq!(
        (
            d.host.as_str(),
            d.address.as_str(),
            d.version.as_str(),
            d.state.as_str()
        ),
        ("studio", "ada@studio", "2026.12.14", "approve")
    );
    assert!(
        d.expires_at.parse::<jiff::Timestamp>().is_ok(),
        "{}",
        d.expires_at
    );
    let link = d.link;
    let fragment = gruntas_client::add_link::Fragment::parse(
        link.strip_prefix("https://gruntas.com/add#")
            .expect("a gruntas.com add link"),
    )
    .expect("the link's fragment reads");
    assert!(
        b.ssh_log().contains("option -o BatchMode=yes"),
        "unattended, ssh asks nothing: {}",
        b.ssh_log()
    );
    // In words: the approval line and the link alone, the same link while
    // B's wait holds.
    let out = b
        .agent_on_a(
            &w.url,
            &["machines", "add", "ssh://ada@studio", "--format", "human"],
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text,
        format!("Approve adding studio on a phone or browser:\n\n    {link}\n")
    );
    world::golden("machines-add-unattended", &b10_plain(&text));
    // B's wait, held as its server would hold it, the link it waits on.
    let t = pty::Pty::spawn(b.setup(&w.url), 100, 40);
    assert_eq!(b.link_on(&t), link, "B waits on the link the agent printed");
    w.machines[0]
        .client(&w.url)
        .put_presence(b"host", 120)
        .unwrap();
    let act = w.approve_link(&fragment, "studio", world::os_name());
    w.order(&act, &w.sign(&act), &fragment.code.to_string(), &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added", "{}", t.text());
    t.wait_for("joined", world::WAIT)
        .unwrap_or_else(|| panic!("B never said it joined:\n{}", t.text()));
    let b_id = b.keys().device().unwrap().unwrap().id();
    assert!(
        w.listed()
            .iter()
            .any(|(id, name)| *id == b_id && name == "studio"),
        "the host is added: {:?}",
        w.listed()
    );
    assert!(b.signed_in(), "B collected its own sign-in");
}

/// `gruntas config set join <args>` at machine `n`'s terminal, a pty, as
/// the person (or with `agent`, a harness's process on it): whether it
/// succeeded, and the screen as the person reads it.
fn b10_join_at_terminal(w: &world::World, n: usize, args: &[&str], agent: bool) -> (bool, String) {
    let mut c = w.gruntas_on(n, &[&["config", "set", "join"][..], args].concat());
    if agent {
        c.env("CLAUDECODE", "1");
    }
    let mut t = pty::Pty::spawn(c, 100, 40);
    let status = t
        .wait(world::WAIT)
        .unwrap_or_else(|| panic!("`config set join` never ended:\n{}", t.text()));
    (status.success(), t.text().replace("\r\n", "\n"))
}

/// D9, D13 through the command: `gruntas config set join code` at a
/// person's terminal turns lock mode on, kept on that machine's disk, and
/// `link` lifts it, each in its own screen; an agent holding the terminal
/// is refused and nothing is signed; `--json` answers in its schema.
#[test]
fn b10_lock_mode_is_set_and_lifted_at_a_terminal_through_the_command() {
    let w = world::World::new(world::Pinned::Yes);
    let kept = || add_link::Kept::read(&w.adding(1).home).unwrap().locks.on();
    // An agent with a terminal: refused, nothing kept or published.
    let (ok, refused) = b10_join_at_terminal(&w, 1, &["code"], true);
    assert!(
        !ok && refused.contains("How machines join is set at a terminal only"),
        "{refused}"
    );
    assert!(!kept() && !w.locked_afresh(), "nothing signed");
    world::golden("config-join-refused", &refused);
    // The person: on, kept here and published.
    let (ok, locked) = b10_join_at_terminal(&w, 1, &["code"], false);
    assert!(ok, "{locked}");
    assert!(
        kept() && w.locked_afresh(),
        "kept here, and read afresh: {locked}"
    );
    world::golden("config-join-locked", &locked);
    // And off.
    let (ok, lifted) = b10_join_at_terminal(&w, 1, &["link"], false);
    assert!(ok, "{lifted}");
    assert!(!kept() && !w.locked_afresh(), "{lifted}");
    world::golden("config-join-lifted", &lifted);
    // --json: every field and no other, for each value.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Envelope {
        ok: bool,
        data: JoinMode,
        summary: String,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct JoinMode {
        join: String,
        locked: bool,
    }
    for (value, locked) in [("code", true), ("link", false)] {
        let (ok, said) = b10_join_at_terminal(&w, 1, &[value, "--json"], false);
        assert!(ok, "{said}");
        let e: Envelope =
            serde_json::from_str(said.trim()).unwrap_or_else(|err| panic!("{err}: {said}"));
        assert_eq!(
            (e.data.join.as_str(), e.data.locked),
            (value, locked),
            "{said}"
        );
        assert_eq!(kept(), locked);
    }
}

/// D9, D13: under lock mode, an unattended agent's `machines add <host>`
/// is told links can't add machines, with the command a person runs, and
/// nothing reaches ssh: no gruntas installed for a link every machine
/// refuses.
#[test]
fn b10_under_lock_mode_an_unattended_agent_gets_no_link() {
    let w = world::World::new(world::Pinned::Yes);
    assert!(b10_join_at_terminal(&w, 1, &["code"], false).0);
    let b = world::SetupHome::new("b10-locked-agent");
    // A, the machine the agent runs on, holds lock mode as the server did.
    for f in [add_link::FILE, add_link::WRITTEN] {
        std::fs::copy(w.adding(1).home.join(f), b.a_home().join(f)).unwrap();
    }
    let out = b
        .agent_on_a(&w.url, &["machines", "add", "ssh://ada@studio"])
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("Links can't add machines now, so nothing was installed")
            && said.contains("gruntas machines add ada@studio"),
        "{said}"
    );
    assert!(!said.contains("https://gruntas.com/add#"), "{said}");
    assert!(b.ssh_log().is_empty(), "ssh never ran: {}", b.ssh_log());
}

/// D9, B10 end to end: the real `gruntas machines remove`, at the laptop's
/// terminal, which never read the lock, removes the server that set lock
/// mode; the lock it carries holds on the list as it is after the removal.
#[test]
fn b10_machines_remove_carries_the_removed_machines_lock() {
    let w = world::World::new(world::Pinned::Yes);
    assert!(b10_join_at_terminal(&w, 1, &["code"], false).0);
    let mut t = pty::Pty::spawn(w.gruntas_on(0, &["machines", "remove", "server"]), 100, 40);
    t.wait_for("Remove?", world::WAIT)
        .unwrap_or_else(|| panic!("no question:\n{}", t.text()));
    t.write(b"y\r");
    let status = t
        .wait(world::WAIT)
        .unwrap_or_else(|| panic!("`machines remove` never ended:\n{}", t.text()));
    assert!(status.success(), "{}", t.text());
    assert!(
        !t.text().contains("may not hold"),
        "the carry went through: {}",
        t.text()
    );
    // The list as served now, without the server: only the carried lock
    // can hold lock mode on it.
    let served = w.machines[0].client(&w.url).device_list_all().unwrap();
    let entries: Vec<gruntas_client::device_chain::SignedEntry> = served
        .entries
        .iter()
        .map(|e| {
            gruntas_client::device_chain::SignedEntry::from_parts(
                gruntas_client::e2e::unhex(&e.entry).unwrap(),
                &gruntas_client::e2e::unhex(&e.signatures).unwrap(),
            )
            .unwrap()
        })
        .collect();
    let chain = gruntas_client::device_chain::Chain::verify(&entries, None).unwrap();
    assert!(
        !chain.devices().iter().any(|d| d.id() == w.machines[1].id()),
        "the server is removed"
    );
    let (_, keys) = w.list();
    let record = add_link::read_record(&w.machines[0].client(&w.url), &w.person, &keys).unwrap();
    let mut locks = gruntas_client::add_machine::Locks::default();
    locks.take(&w.person, &chain, &record.verified(&w.person, &chain).locks);
    assert!(locks.on(), "a machine reading afresh is still locked");
    assert!(
        add_link::Kept::read(&w.adding(0).home).unwrap().locks.on(),
        "the remover holds what it carried"
    );
}

/// The security review of B10: `config set join` rewrites the kept file
/// under the lock the server's `judge` and `learn` hold, so the two never
/// interleave. While the lock is held (here, as the server holds it), the
/// command waits; a write the holder makes meanwhile (a floor raised) is
/// still there after the command's own, and so is the command's lock.
#[test]
fn b10_config_set_join_waits_for_the_servers_write_of_the_kept_file() {
    let w = world::World::new(world::Pinned::Yes);
    let home = w.adding(1).home;
    let held = add_link::Kept::hold(&home).unwrap();
    let c = w.gruntas_on(1, &["config", "set", "join", "code"]);
    let command = std::thread::spawn(move || {
        let mut t = pty::Pty::spawn(c, 100, 40);
        let status = t.wait(world::WAIT);
        (status.is_some_and(|s| s.success()), t.text())
    });
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert!(!command.is_finished(), "the command waits for the lock");
    assert!(
        !add_link::Kept::read(&home).unwrap().locks.on(),
        "and has written nothing"
    );
    // The server's write, made under the lock.
    let mut kept = add_link::Kept::read(&home).unwrap();
    kept.approval_keys = 99;
    kept.write(&home).unwrap();
    drop(held);
    let (ok, said) = command.join().unwrap();
    assert!(ok, "{said}");
    let kept = add_link::Kept::read(&home).unwrap();
    assert!(kept.locks.on(), "the command's lock is kept");
    assert_eq!(kept.approval_keys, 99, "the server's write is not undone");
}

/// D9, D13: `gruntas config set join code` is refused off a terminal; at
/// one it turns lock mode on (`Locks::lock`), kept on the machine's disk
/// before it is published, and back off (`Locks::unlock`); under it an
/// approval is refused, in one line; and a machine that removes the one
/// that locked carries its open lock (`Locks::carry`), also when it never
/// saw it, so a machine reading the records afresh is still locked.
#[test]
fn b10_lock_mode_is_set_at_a_terminal_and_refuses_approvals() {
    let w = world::World::new(world::Pinned::Yes);
    // Off a terminal, by an agent: refused before anything is read or signed.
    let b = world::SetupHome::new("b10-lock");
    for value in ["code", "link"] {
        let out = b
            .agent_on_a(&w.url, &["config", "set", "join", value])
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!out.status.success(), "{said}");
        assert!(said.contains("set at a terminal only"), "{said}");
        assert!(
            said.contains(&format!("gruntas config set join {value}")),
            "{said}"
        );
    }
    // At the server's terminal: on, kept, and every machine refuses.
    assert!(b10_join_at_terminal(&w, 1, &["code"], false).0);
    assert!(
        add_link::Kept::read(&w.adding(1).home).unwrap().locks.on(),
        "kept on the machine that set it"
    );
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "locked");
    let line = gruntas_client::add_machine::Refusal::Locked.to_string();
    assert!(
        !line.contains('\n') && line.contains("code"),
        "one line, naming the way in: {line}"
    );
    assert!(
        !w.listed().iter().any(|(id, _)| *id == b.id()),
        "nothing added"
    );
    // Off again, at the same terminal: the next approval adds.
    assert!(b10_join_at_terminal(&w, 1, &["link"], false).0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "added");
    joining.join().unwrap().unwrap();
    // On again; the laptop, which never read it, removes the server.
    assert!(b10_join_at_terminal(&w, 1, &["code"], false).0);
    let fresh = std::env::temp_dir().join(format!(
        "b10-remover-{}-{}",
        std::process::id(),
        world::uuid()
    ));
    std::fs::create_dir_all(&fresh).unwrap();
    w.carry(0, &fresh, w.machines[1].id());
    assert!(
        add_link::Kept::read(&fresh).unwrap().locks.on(),
        "the remover holds what it carried"
    );
    w.remove(w.machines[1].id());
    assert!(
        w.locked_afresh(),
        "a machine that never saw the lock is locked by the carry"
    );
    let _ = std::fs::remove_dir_all(&fresh);
}

// ------------------------------------- B11: hostile registry (R-ONB2-19)
//
// Each through the devregistry stand-in misbehaving on purpose: no device
// is added, nothing sealed opens, and each machine gives at most one guess
// at the code. A withheld request, order or chain is `new_machine_join.rs`'s.

/// R-ONB2-19 (built by B03): a request the registry swapped (the browser
/// approved another key hash, name or OS than B's MAC covers) fails at B's
/// confirmation, and adds no device.
#[test]
fn b11_hostile_a_forged_or_swapped_request() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    // The page was shown another name than B's own.
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let mut act = w.approve(&b);
    act.name = "desk".into();
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "failed");
    assert!(joining.join().unwrap().is_err());
    // Another machine's keys behind the request.
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let mut act = w.approve(&b);
    act.key_hash = w.new_machine("other", "macOS").key_hash();
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "failed");
    assert!(joining.join().unwrap().is_err());
    assert_eq!(w.listed().len(), 3, "no device added: {:?}", w.listed());
}

/// R-ONB2-19 (built by B03): an approval or order replayed, to the same
/// machine or another, adds no second device.
#[test]
fn b11_hostile_a_replayed_approval() {
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_pairing_links/hostile?split_claims=1");
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    let approval = w.sign(&act);
    w.order(&act, &approval, &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    // The same order replayed to the machine, restarted.
    let again = w.host(0);
    w.replay(0, &again);
    assert_eq!(world::outcome(&again), "seen");
    // The same approval to the other machine, which a hostile registry
    // tells its claim is the one kept: its pairing is never opened.
    let other = w.host(1);
    let ids = w.order(&act, &approval, &b.code, &[1]);
    w.deliver(1, &other);
    assert_eq!(world::outcome_of(&other, &ids[0]), "failed");
    assert_eq!(
        w.listed().iter().filter(|(id, _)| *id == b.id()).count(),
        1,
        "one device"
    );
}

/// The reviews: a registry that answers the claim with none kept (a 200
/// with `machine_claim: null`) has withheld it. It is not another
/// machine's add: this machine says it failed, and opens nothing.
#[test]
fn b11_hostile_a_claim_answered_with_none_kept() {
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_pairing_links/hostile?withhold_claim=1");
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "failed", "not elsewhere");
    assert!(b.pairing(&w.url).is_err(), "no pairing opened");
    assert!(!w.listed().iter().any(|(id, _)| *id == b.id()));
}

/// R-ONB2-19 (built by B03): a withheld approval or claim adds nothing; a
/// lock-mode record withheld after a machine took it, or a rolled-back
/// record without it, never turns lock mode off there.
#[test]
fn b11_hostile_withheld_records() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    // The claim withheld: the request is not routed to the person.
    let b = w.new_machine("studio", "macOS");
    let act = AddMachine {
        request: b.route.clone(),
        ..w.approve(&w.new_machine("x", "macOS"))
    };
    let act = AddMachine {
        key_hash: b.key_hash(),
        ..act
    };
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    // No claim answered is not taken for another machine's: it fails here,
    // and the request, seen, is not taken again.
    assert_eq!(
        world::outcome_of(&host, &ids[0]),
        "failed",
        "no claim kept: nothing acts"
    );
    assert!(b.pairing(&w.url).is_err());
    // The approval withheld: no order, nothing happens.
    let b = w.new_machine("desk", "macOS");
    w.approve(&b);
    w.deliver(0, &host);
    assert!(b.pairing(&w.url).is_err());
    // Lock mode: taken here, then the registry rolls the record back to
    // a revision without it.
    w.stand_in("POST", "/_records/hostile?act=record");
    w.pin(1, &w.approver, &w.person.clone());
    w.lock(1);
    let b = w.new_machine("lab", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "locked");
    w.stand_in(
        "POST",
        "/_records/hostile?act=serve&kind=approver_pins&index=0&revision=9",
    );
    let b = w.new_machine("lab", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(
        world::outcome_of(&host, &ids[0]),
        "locked",
        "lock mode outlives the record's rollback"
    );
    // The old record served under revision 9 does not open there, so the
    // registry's number alone raises no floor, which would refuse every
    // genuine record after it.
    let floor = add_link::Kept::read(&w.adding(0).home)
        .unwrap()
        .record_revision;
    assert!(
        floor > 0 && floor < 9,
        "the floor is the revision a record opened at, not the row's: {floor}"
    );
}

/// R-ONB2-19 (built by B03): each machine handed its own claim gives two
/// pairings tried against one code at most, and B is added once; a forged
/// claim is no machine's own.
#[test]
fn b11_hostile_a_forged_or_split_claim() {
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_pairing_links/hostile?split_claims=1");
    // Each machine opens a pairing of its own; B answers one, and the
    // other waits for a hello that never comes.
    let wait = std::time::Duration::from_secs(4);
    let (a, c) = (w.host_waiting(0, wait), w.host_waiting(1, wait));
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0, 1]);
    std::thread::scope(|s| {
        s.spawn(|| w.deliver(0, &a));
        s.spawn(|| w.deliver(1, &c));
    });
    let mut both = [world::outcome(&a), world::outcome(&c)];
    both.sort();
    assert_eq!(both, ["added".to_string(), "failed".to_string()]);
    joining.join().unwrap().unwrap();
    assert_eq!(
        w.listed().iter().filter(|(id, _)| *id == b.id()).count(),
        1,
        "added once"
    );
    // A claim naming the laptop, signed by the server: not the laptop's.
    let (chain, _) = w.list();
    let mut forged = Claim::new(&act, &w.machines[1].id(), &w.machines[1].sk()).unwrap();
    forged.machine = w.machines[0].id().to_string();
    assert!(!forged.is_mine(&act, &w.machines[0].id(), &chain));
}

/// R-ONB2-19 (built by B03): an order moved to another id, another
/// machine or another person does not open, and is not taken.
#[test]
fn b11_hostile_a_moved_sealed_order() {
    let w = world::World::new(world::Pinned::Yes);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let (chain, keys) = w.list();
    let order = Order::new(
        act.clone(),
        w.sign(&act),
        PairingCode::parse(&b.code).unwrap(),
    );
    let id = world::uuid();
    let for_laptop = order
        .seal(&id, &w.browser.id(), &w.machines[0].id(), &chain, &keys)
        .unwrap();
    let laptop = w.machines[0].id();
    let delivered = |id: &str, sealed: &[u8]| DeliveredCommand {
        id: id.into(),
        from: w.browser.id().to_string(),
        sealed: sealed.to_vec(),
        ..Default::default()
    };
    assert!(add_link::is_order(
        &delivered(&id, &for_laptop),
        &laptop,
        &keys,
        &chain
    ));
    assert!(
        !add_link::is_order(
            &delivered(&world::uuid(), &for_laptop),
            &laptop,
            &keys,
            &chain
        ),
        "another id"
    );
    assert!(
        !add_link::is_order(
            &delivered(&id, &for_laptop),
            &w.machines[1].id(),
            &keys,
            &chain
        ),
        "another machine"
    );
    let other = world::World::new(world::Pinned::Yes);
    let (their_chain, their_keys) = other.list();
    assert!(
        !add_link::is_order(
            &delivered(&id, &for_laptop),
            &laptop,
            &their_keys,
            &their_chain
        ),
        "another person"
    );
    // Through the registry: the laptop's order sent to the server.
    let host = w.host(1);
    w.browser
        .client(&w.url)
        .send_host_command(&w.machines[1].id().to_string(), &id, &for_laptop)
        .unwrap();
    w.deliver(1, &host);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(host.add_outcomes().is_empty(), "nothing taken");
}

/// Built by B09 (D11): the person's list with a machine (`host`) and a
/// kit, a browser added to it, and the restore blob that browser sealed at
/// its pairing under the approval seed `seed`, over the list's head then.
#[cfg(feature = "harness")]
mod restore {
    use gruntas_client::device_chain::{Chain, Change, Kind, SignedEntry, Subject};
    use gruntas_client::e2e::{DeviceKey, SigningKey};
    use gruntas_client::restore_blob::{BlobKey, Contents};
    use gruntas_client::user_key::UserKeys;

    pub const T: u64 = 1_790_000_000;
    pub const PERSON: &str = "u_42";

    pub struct Dev {
        pub key: DeviceKey,
        pub signing: SigningKey,
    }

    impl Dev {
        pub fn new() -> Dev {
            Dev {
                key: DeviceKey::generate(),
                signing: SigningKey::generate(),
            }
        }
        pub fn subject(&self, kind: Kind, name: &str) -> Subject {
            Subject {
                kind,
                name: name.into(),
                os: "linux".into(),
                device: self.key.public(),
                signing: self.signing.public(),
            }
        }
    }

    pub struct World {
        pub host: Dev,
        pub entries: Vec<SignedEntry>,
        pub chain: Chain,
        pub keys: UserKeys,
        /// The list before the browser was added: a rolled-back one.
        pub before: Vec<SignedEntry>,
        pub blob: Vec<u8>,
    }

    impl World {
        pub fn new(seed: &[u8]) -> World {
            let (host, kit, browser) = (Dev::new(), Dev::new(), Dev::new());
            let (chain, first) = Chain::start(
                host.subject(Kind::Device, "studio"),
                &host.signing,
                Some((kit.subject(Kind::Recovery, "kit"), &kit.signing)),
                T,
            )
            .unwrap();
            let (next, added) = chain
                .batch(
                    &first.newest,
                    vec![Change::Add(
                        browser.subject(Kind::Browser, "Firefox on Linux"),
                    )],
                    host.key.id(),
                    &host.signing,
                    T + 1,
                )
                .unwrap();
            let entries = [first.entries.clone(), added.entries].concat();
            let keys = UserKeys::new(added.newest, added.links).unwrap();
            let contents = Contents {
                person: PERSON.into(),
                account: None,
                device: DeviceKey::from_secret(&browser.key.secret_bytes()[..]).unwrap(),
                signing: SigningKey::from_secret(&browser.signing.secret_bytes()[..]).unwrap(),
                keys: UserKeys::new(keys.newest().clone(), Vec::new()).unwrap(),
                root: next.root(),
                head: next.head(),
            };
            let blob = contents.seal(&BlobKey::from_seed(seed).unwrap()).unwrap();
            World {
                host,
                chain: next,
                keys,
                before: first.entries,
                entries,
                blob,
            }
        }

        /// Whether a fresh browser restores from `blob` with `seed` and the list `entries`, or why not.
        pub fn restore(seed: &[u8], blob: &[u8], entries: &[SignedEntry]) -> Result<(), String> {
            Contents::open(&BlobKey::from_seed(seed)?, blob)?
                .chain(entries)
                .map(|_| ())
        }
    }
}

#[test]
#[cfg(feature = "harness")]
fn b11_hostile_a_swapped_or_rolled_back_blob() {
    use gruntas_client::device_chain::{Change, Kind};
    use restore::{Dev, T, World};
    let seed = [0x42u8; 32];
    let w = World::new(&seed);
    assert!(
        World::restore(&seed, &w.blob, &w.entries).is_ok(),
        "the honest blob and list restore"
    );
    // Swapped: another browser's or another person's blob served under this
    // passkey's credential id opens with nothing this passkey gives.
    let theirs = World::new(&[0x99; 32]);
    assert!(
        World::restore(&seed, &theirs.blob, &theirs.entries).is_err(),
        "another passkey's blob"
    );
    assert!(World::restore(&seed, &theirs.blob, &w.entries).is_err());
    // Its own blob with another person's list: another root.
    assert!(
        World::restore(&seed, &w.blob, &theirs.entries)
            .unwrap_err()
            .contains("device_list_reset")
    );
    // A list rolled back below the head the blob sealed, or forked at it.
    assert!(
        World::restore(&seed, &w.blob, &w.before)
            .unwrap_err()
            .contains("device_list_refused"),
        "rolled back"
    );
    let first = gruntas_client::device_chain::Chain::verify(&w.before, None).unwrap();
    let other = Dev::new();
    let (_, fork) = first
        .batch(
            &w.keys.open(1).unwrap(),
            vec![Change::Add(other.subject(Kind::Device, "laptop"))],
            w.host.key.id(),
            &w.host.signing,
            T + 1,
        )
        .unwrap();
    let forked = [w.before.clone(), fork.entries].concat();
    assert!(
        World::restore(&seed, &w.blob, &forked)
            .unwrap_err()
            .contains("device_list_refused"),
        "forked at the sealed head"
    );
    // A blob sealing an older head, served with today's list where the
    // browser is gone: restores nothing.
    let me = w
        .chain
        .devices()
        .iter()
        .find(|d| d.kind == Kind::Browser)
        .unwrap()
        .clone();
    let (_, removed) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(gruntas_client::device_chain::Subject::of(
                &me,
            ))],
            w.host.key.id(),
            &w.host.signing,
            T + 2,
        )
        .unwrap();
    let today = [w.entries.clone(), removed.entries].concat();
    assert!(
        World::restore(&seed, &w.blob, &today)
            .unwrap_err()
            .contains("device_removed")
    );
}

/// R-ONB2-19 (built by B03): a pin from a machine since removed, or
/// signed for another person, pins nothing; an approval keys record rolled
/// back to a key since replaced is refused, and approves nothing.
#[test]
fn b11_hostile_pins() {
    // Only the server pinned the key, for another person; then for this
    // one, and then the server is removed.
    let w = world::World::new(world::Pinned::No);
    w.pin(1, &w.approver, "u_someone_else");
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(
        world::outcome_of(&host, &ids[0]),
        "approval_not_pinned",
        "another person's pin"
    );
    w.pin(1, &w.approver, &w.person.clone());
    w.remove(w.machines[1].id());
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(
        world::outcome_of(&host, &ids[0]),
        "approval_not_pinned",
        "a removed machine's pin"
    );
    // The key replaced; a registry serving the old record again.
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_records/hostile?act=record");
    w.republish(&w.approver, 2);
    let new = ApprovalKey::from_seed(&[9; 32]).unwrap();
    w.republish(&new, 3);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &act.approve(&new).unwrap(), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(
        world::outcome_of(&host, &ids[0]),
        "approval_not_pinned",
        "the new key is not pinned yet"
    );
    // Rolled back to revision 2, the old, pinned key: refused below the
    // revision this machine took, after a restart too.
    w.stand_in(
        "POST",
        "/_records/hostile?act=serve&kind=approvalKeys&index=0",
    );
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    let restarted = w.host(0);
    w.deliver(0, &restarted);
    assert_eq!(
        world::outcome_of(&restarted, &ids[0]),
        "retry",
        "a rolled-back record is refused"
    );
    assert!(b.pairing(&w.url).is_err());
}

/// The advisor's first finding: a machine reads the approver pins on its
/// presence refresh, with no order to judge, so a lock set is held before
/// any add. An order then served with the pre-lock record (rolled back to
/// its revision, or re-served under a higher one) is refused `locked` at a
/// machine that has judged no add since the lock.
#[test]
fn b11_hostile_a_lock_learned_before_any_order() {
    for served in ["index=0", "index=0&revision=9"] {
        let w = world::World::new(world::Pinned::Yes);
        w.stand_in("POST", "/_records/hostile?act=record");
        // A record before the lock (a pin), then the lock.
        w.pin(1, &w.approver, &w.person.clone());
        w.lock(1);
        let host = w.host(0);
        // The refresh: nothing delivered, the records read.
        host.learn_now(&w.adding(0)).unwrap();
        let kept = add_link::Kept::read(&w.adding(0).home).unwrap();
        assert!(
            kept.locks.on(),
            "{served}: the lock is held before any order"
        );
        assert!(
            kept.record_revision >= 2,
            "{served}: the floor raised to the lock's revision"
        );
        // The registry serves the record from before the lock, with an order.
        w.stand_in(
            "POST",
            &format!("/_records/hostile?act=serve&kind=approver_pins&{served}"),
        );
        let b = w.new_machine("studio", "macOS");
        let act = w.approve(&b);
        let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
        w.deliver(0, &host);
        assert_eq!(world::outcome_of(&host, &ids[0]), "locked", "{served}");
        assert!(b.pairing(&w.url).is_err(), "{served}: no pairing opened");
        assert!(
            !w.listed().iter().any(|(id, _)| *id == b.id()),
            "{served}: nothing added"
        );
    }
}

/// R-ONB2-19 (built by B03): lock mode a machine took survives its
/// restart and its signer's removal, whatever the registry serves after.
/// (Setting it at a terminal and carrying it on removal are B10's.)
#[test]
fn b11_hostile_lock_mode() {
    let w = world::World::new(world::Pinned::Yes);
    w.lock(1);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "locked");
    assert!(
        add_link::Kept::read(&w.adding(0).home).unwrap().locks.on(),
        "kept on disk"
    );
    // Its signer removed: its record no longer verifies, and the lock
    // taken holds, after a restart too.
    w.remove(w.machines[1].id());
    let restarted = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &restarted);
    assert_eq!(world::outcome_of(&restarted, &ids[0]), "locked");
    // The file that holds it damaged or emptied: never read as no lock.
    for damaged in [&b""[..], b"{\"locks\":", b"[]"] {
        std::fs::write(w.adding(0).home.join(add_link::FILE), damaged).unwrap();
        let restarted = w.host(0);
        let b = w.new_machine("studio", "macOS");
        let act = w.approve(&b);
        let ids = w.order(&act, &w.sign(&act), &b.code, &[0]);
        w.deliver(0, &restarted);
        assert_eq!(
            world::outcome_of(&restarted, &ids[0]),
            "retry",
            "a file that does not read takes no add"
        );
        assert!(b.pairing(&w.url).is_err(), "no pairing opened");
    }
}

/// R-ONB2-19 (built by B03): an order sealed under an older user key
/// generation, or from a browser since removed, does not open.
#[test]
fn b11_hostile_stale_orders() {
    let w = world::World::new(world::Pinned::Yes);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let (chain, keys) = w.list();
    let id = world::uuid();
    let sealed = Order::new(
        act.clone(),
        w.sign(&act),
        PairingCode::parse(&b.code).unwrap(),
    )
    .seal(&id, &w.browser.id(), &w.machines[0].id(), &chain, &keys)
    .unwrap();
    let d = DeliveredCommand {
        id: id.clone(),
        from: w.browser.id().to_string(),
        sealed,
        ..Default::default()
    };
    assert!(add_link::is_order(&d, &w.machines[0].id(), &keys, &chain));
    // The key rotated (the server removed): the old generation's order.
    w.remove(w.machines[1].id());
    let (chain, keys) = w.list();
    assert!(
        !add_link::is_order(&d, &w.machines[0].id(), &keys, &chain),
        "an older generation"
    );
    // The browser removed.
    let sealed = Order::new(
        act.clone(),
        w.sign(&act),
        PairingCode::parse(&b.code).unwrap(),
    )
    .seal(&id, &w.browser.id(), &w.machines[0].id(), &chain, &keys)
    .unwrap();
    w.remove(w.browser.id());
    let (chain, keys) = w.list();
    let d = DeliveredCommand {
        id,
        from: w.browser.id().to_string(),
        sealed,
        ..Default::default()
    };
    assert!(
        !add_link::is_order(&d, &w.machines[0].id(), &keys, &chain),
        "a removed browser"
    );
}

/// R-ONB2-19 (built by B03): a claim signed by a removed or unlisted
/// machine, or a machine's own claim for another act, acts on nothing.
#[test]
fn b11_hostile_claims() {
    let w = world::World::new(world::Pinned::Yes);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let other = AddMachine {
        name: "desk".into(),
        ..act.clone()
    };
    let (chain, _) = w.list();
    let laptop = w.machines[0].id();
    assert!(
        Claim::new(&act, &laptop, &w.machines[0].sk())
            .unwrap()
            .is_mine(&act, &laptop, &chain)
    );
    assert!(
        !Claim::new(&other, &laptop, &w.machines[0].sk())
            .unwrap()
            .is_mine(&act, &laptop, &chain),
        "its claim for another act"
    );
    let stranger = world::Dev::new("stranger");
    assert!(
        !Claim::new(&act, &stranger.id(), &stranger.sk())
            .unwrap()
            .is_mine(&act, &stranger.id(), &chain),
        "an unlisted machine"
    );
    let server = w.machines[1].id();
    let theirs = Claim::new(&act, &server, &w.machines[1].sk()).unwrap();
    w.remove(server);
    let (chain, _) = w.list();
    assert!(!theirs.is_mine(&act, &server, &chain), "a removed machine");
    assert!(!theirs.is_mine(&act, &laptop, &chain));
}

/// R-ONB2-19 (built by B03): an old request shown to the browser again
/// adds nothing: its act has expired, or its request is seen.
#[test]
fn b11_hostile_a_replayed_request() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    // Approved again, freshly: seen.
    let again = AddMachine {
        expires: (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(9)).to_string(),
        ..act.clone()
    };
    let ids = w.order(&again, &w.sign(&again), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome_of(&host, &ids[0]), "seen");
    // Its old approval, long after: expired, at the server too.
    let old = AddMachine {
        expires: (jiff::Timestamp::now() - jiff::SignedDuration::from_mins(20)).to_string(),
        ..act
    };
    let server = w.host(1);
    let ids = w.order(&old, &w.sign(&old), &b.code, &[1]);
    w.deliver(1, &server);
    assert_eq!(world::outcome_of(&server, &ids[0]), "expired");
    assert_eq!(w.listed().iter().filter(|(id, _)| *id == b.id()).count(), 1);
}

/// R-ONB2-19 (built by B03): for a re-approval of the same request, the
/// machine that acted finds it seen, and another, handed the old kept
/// claim, finds it is not its own.
#[test]
fn b11_hostile_a_replayed_claim() {
    let w = world::World::new(world::Pinned::Yes);
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    let again = AddMachine {
        expires: (jiff::Timestamp::now() + jiff::SignedDuration::from_mins(9)).to_string(),
        ..act
    };
    let ids = w.order(&again, &w.sign(&again), &b.code, &[0, 1]);
    let server = w.host(1);
    w.deliver(0, &host);
    w.deliver(1, &server);
    assert_eq!(world::outcome_of(&host, &ids[0]), "seen");
    assert_eq!(
        world::outcome_of(&server, &ids[1]),
        "elsewhere",
        "the laptop's old claim is not the server's"
    );
    assert_eq!(w.listed().iter().filter(|(id, _)| *id == b.id()).count(), 1);
}

#[test]
#[cfg(feature = "harness")]
fn b11_hostile_a_forged_or_withheld_blob() {
    use gruntas_client::add_machine::{AddMachine, Order, RequestKind};
    use gruntas_client::approval::ApprovalKey;
    use gruntas_client::device_chain::Kind;
    use gruntas_client::pairing::PairingCode;
    use restore::{PERSON, World};
    let seed = [0x42u8; 32];
    let w = World::new(&seed);
    // Forged: any byte changed, the format byte, cut short, or grown past
    // what the registry keeps: nothing opens, so no approver is rebuilt.
    let mut tries = Vec::new();
    for i in [0, 1, 12, 30, w.blob.len() - 1] {
        let mut b = w.blob.clone();
        b[i] ^= 0x01;
        tries.push(b);
    }
    tries.push(w.blob[..w.blob.len() - 1].to_vec());
    tries.push([w.blob.clone(), vec![0; 4096]].concat());
    // Withheld: the registry serves none (or an empty one).
    tries.push(Vec::new());
    for b in &tries {
        assert!(
            World::restore(&seed, b, &w.entries).is_err(),
            "{} bytes",
            b.len()
        );
    }
    // And an approver rebuilt from no blob opens nothing at a machine: an
    // order sealed by a browser key the list doesn't hold is refused.
    let act = AddMachine {
        person: PERSON.into(),
        request: "7k2m9x4hq3n8d".into(),
        kind: RequestKind::Machine,
        key_hash: "bjy552dv0q9pbbhj".into(),
        name: "studio-mac".into(),
        os: "macOS".into(),
        expires: "2026-12-16T10:10:00Z".into(),
    };
    let approval = act
        .approve(&ApprovalKey::from_seed(&seed).unwrap())
        .unwrap();
    let browser = w
        .chain
        .devices()
        .iter()
        .find(|d| d.kind == Kind::Browser)
        .unwrap()
        .id();
    let order = Order::new(act, approval, PairingCode::parse("ab3dk7pq").unwrap())
        .seal("c1", &browser, &w.host.key.id(), &w.chain, &w.keys)
        .unwrap();
    let stranger = gruntas_client::e2e::DeviceKey::generate().id();
    assert!(
        Order::open(&order, "c1", &stranger, &w.host.key.id(), &w.keys, &w.chain).is_err(),
        "not from a browser on the list"
    );
}

/// R-ONB2-19 (built by B03): a device list rolled back to before the
/// browser was listed opens none of its orders and verifies none of the
/// pins for it; a forged entry does not verify at all.
#[test]
fn b11_hostile_a_forged_chain() {
    let w = world::World::new(world::Pinned::Yes);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    let (chain, keys) = w.list();
    let id = world::uuid();
    let sealed = Order::new(
        act.clone(),
        w.sign(&act),
        PairingCode::parse(&b.code).unwrap(),
    )
    .seal(&id, &w.browser.id(), &w.machines[0].id(), &chain, &keys)
    .unwrap();
    let d = DeliveredCommand {
        id,
        from: w.browser.id().to_string(),
        sealed,
        ..Default::default()
    };
    let rolled = w.rolled_back(1);
    assert!(
        !add_link::is_order(&d, &w.machines[0].id(), &keys, &rolled),
        "the browser is not on the rolled-back list"
    );
    let record = add_link::read_record(&w.machines[0].client(&w.url), &w.person, &keys).unwrap();
    assert_eq!(record.verified(&w.person, &chain).pins.len(), 1);
    assert!(
        record.verified(&w.person, &rolled).pins.is_empty(),
        "no pin for a browser the list does not hold"
    );
    // A forged entry: its signature broken.
    let (_, entries, _) = w.entries();
    let mut forged = entries.clone();
    let last = forged.pop().unwrap();
    let mut bytes = last.bytes.clone();
    *bytes.last_mut().unwrap() ^= 1;
    forged.push(
        gruntas_client::device_chain::SignedEntry::from_parts(bytes, &last.signatures_bytes())
            .unwrap(),
    );
    assert!(gruntas_client::device_chain::Chain::verify(&forged, None).is_err());
}

/// R-ONB2-19 (built by B03): a registry posing as B gets one guess at the
/// code from each machine: the pairing fails, the request is seen there,
/// and no second pairing is opened for it.
#[test]
fn b11_hostile_one_guess_per_machine() {
    let w = world::World::new(world::Pinned::Yes);
    // Each machine handed its own claim, and so a pairing of its own.
    w.stand_in("POST", "/_pairing_links/hostile?split_claims=1");
    let wait = std::time::Duration::from_secs(4);
    let b = w.new_machine("studio", "macOS");
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0, 1]);
    // The impostor answers each machine's pairing with a guess.
    let guess = if b.code.starts_with('K') {
        "7777-7777"
    } else {
        "KKKK-KKKK"
    };
    for n in 0..2 {
        let host = w.host_waiting(n, wait);
        w.deliver(n, &host);
        world::until("this machine's pairing opened", || {
            b.pairing(&w.url)
                .ok()
                .filter(|p| p.joiner_message.is_empty())
        });
        let impostor = b.join_with(&w.url, guess, "studio");
        assert_eq!(
            world::outcome(&host),
            "failed",
            "machine {n}: the guess is wrong"
        );
        assert!(impostor.join().unwrap().is_err());
        assert!(
            b.pairing(&w.url).is_err(),
            "machine {n}: its pairing ended after the one guess"
        );
    }
    // Delivered again, to each machine restarted: no second guess at either.
    for n in 0..2 {
        let restarted = w.host(n);
        w.replay(n, &restarted);
        assert_eq!(world::outcome(&restarted), "seen");
        assert!(b.pairing(&w.url).is_err(), "no pairing opened again");
    }
    assert!(!w.listed().iter().any(|(id, _)| *id == b.id()));
}

// ------------------------------- lc: lock mode carried in the pairing reply

/// To-do 10619423892's setup: lock mode set at the server's terminal by
/// the real command while the registry withholds every lock record (the
/// approver pins served as they were before it), then a new machine,
/// `studio`, added by the server's real `gruntas machines add` and joined
/// by its own real `gruntas sync join`, typing the code. Its gruntas home.
fn lc_added_under_lock_mode(w: &world::World) -> std::path::PathBuf {
    w.stand_in("POST", "/_records/hostile?act=withhold&kind=approver_pins");
    let (ok, said) = b10_join_at_terminal(w, 1, &["code"], false);
    assert!(ok, "{said}");
    assert!(
        add_link::Kept::read(&w.adding(1).home).unwrap().locks.on(),
        "the server holds the lock it set"
    );
    assert!(!w.locked_afresh(), "the registry serves no lock record");
    let (ok, said, b) = lc_studio_added_by(w, 1, true);
    assert!(ok, "{said}");
    b
}

/// A new machine, `studio`, joined by its own real `gruntas sync join`,
/// typing the code machine `n`'s real `gruntas machines add` shows; when
/// `adds`, the add is waited for as one that succeeds. Whether the add
/// succeeded, what machine `n` said (its lines joined, the pty's wraps
/// undone), and studio's gruntas home.
fn lc_studio_added_by(
    w: &world::World,
    n: usize,
    adds: bool,
) -> (bool, String, std::path::PathBuf) {
    let b = w.new_home();
    let mut a = pty::Pty::spawn(w.gruntas_on(n, &["machines", "add"]), 120, 40);
    assert!(
        a.wait_on_screen("Ctrl-C to stop", world::WAIT).is_some(),
        "{}",
        a.screen()
    );
    let screen = a.screen();
    let code = screen
        .lines()
        .find_map(|l| l.trim().strip_prefix("Code: "))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_else(|| panic!("no code: {screen}"))
        .to_string();
    let mut t = pty::Pty::spawn(w.gruntas_at(&b, &["sync", "join"]), 120, 40);
    assert!(
        t.wait_on_screen("? Code:", world::WAIT).is_some(),
        "{}",
        t.screen()
    );
    t.write(format!("{code}\r").as_bytes());
    if adds {
        assert!(
            t.wait_on_screen("Start the server", world::WAIT).is_some(),
            "{}",
            t.screen()
        );
        t.write(b"n\r");
        // The offer to copy the adding machine's accounts (the login copy
        // spec, D7): no.
        assert!(
            t.wait_on_screen("Copy your accounts from", world::WAIT)
                .is_some(),
            "{}",
            t.screen()
        );
        t.write(b"n\r");
        assert!(
            t.wait(world::WAIT).is_some_and(|s| s.success()),
            "{}",
            t.screen()
        );
    }
    let ok = a.wait(world::WAIT).is_some_and(|s| s.success());
    let said = a.text().replace(['\r', '\n'], "");
    if !adds {
        let _ = t.wait(world::WAIT);
    }
    if ok {
        let studio = gruntas_client::keystore::Keystore::new(&b)
            .device_key()
            .unwrap()
            .id();
        assert!(
            w.listed()
                .iter()
                .any(|(id, name)| *id == studio && name == "studio"),
            "studio is listed: {:?}",
            w.listed()
        );
        w.reread();
    }
    (ok, said, b)
}

/// To-do 10619423892 (D9; the advisor rerun's M3, B11): a machine added
/// while lock mode is on is locked from its first start, with the registry
/// withholding every lock record: the server's reply carried its lock,
/// which studio verified on the list the reply did and kept before it held
/// the user key; its server's first read of the registry finds no lock
/// and lifts nothing.
#[test]
fn lc_hostile_a_machine_added_under_lock_mode_is_locked_from_its_first_start() {
    let w = world::World::new(world::Pinned::Yes);
    let b = lc_added_under_lock_mode(&w);
    assert!(
        add_link::Kept::read(&b).unwrap().locks.on(),
        "kept on studio's disk before it serves anything"
    );
    assert!(
        !w.locked_afresh(),
        "the registry still serves no lock record"
    );
    assert!(w.learn_at(&b), "studio's server starts locked");
    assert!(w.learn_at(&b), "and stays so");
}

/// To-do 10619423892: the lock carried to a new machine is lifted there by
/// an unlock taken later, as on any other machine: the server's
/// `gruntas config set join link`, read from the registry once it serves
/// the records again.
#[test]
fn lc_an_unlock_taken_later_lifts_the_carried_lock() {
    let w = world::World::new(world::Pinned::Yes);
    let b = lc_added_under_lock_mode(&w);
    assert!(w.learn_at(&b), "locked from its first start");
    w.stand_in("POST", "/_records/hostile?act=release&kind=approver_pins");
    let (ok, said) = b10_join_at_terminal(&w, 1, &["link"], false);
    assert!(ok, "{said}");
    assert!(
        !add_link::Kept::read(&w.adding(1).home).unwrap().locks.on() && !w.locked_afresh(),
        "lifted on the server and read afresh"
    );
    assert!(!w.learn_at(&b), "and on studio, which read the unlock");
}

/// To-do 10619423892's review, M1: a lock whose setter was removed is
/// carried by the machine that adds one later, from the lock it holds,
/// when the remover's carry never reached it. The server sets lock mode
/// and the laptop reads it; the registry then freezes the lock records and
/// the server is removed, so the record the laptop kept no longer
/// verifies and no carry is served. The laptop's real `machines add` signs
/// the carry itself, keeps it, publishes it, and studio is locked from its
/// first start. Once the registry serves the records again, the unlock
/// taken at a third machine, `desk`, lifts it on studio and on the laptop
/// (the second review's Major: the carry was kept and never published).
#[test]
fn lc_hostile_a_lock_whose_setter_was_removed_still_locks_a_machine_added_after() {
    let mut w = world::World::new(world::Pinned::Yes);
    w.add_desk();
    let (ok, said) = b10_join_at_terminal(&w, 1, &["code"], false);
    assert!(ok, "{said}");
    assert!(w.learn_on(0), "the laptop read the server's lock");
    assert!(w.learn_on(2), "and so did the desk");
    w.stand_in("POST", "/_records/hostile?act=withhold&kind=approver_pins");
    w.remove(w.machines[1].id());
    assert!(
        !w.locked_afresh(),
        "the server's lock no longer verifies, and no carry is served"
    );
    let (ok, said, b) = lc_studio_added_by(&w, 0, true);
    assert!(ok, "{said}");
    let kept = add_link::Kept::read(&w.adding(0).home).unwrap();
    assert!(
        kept.locks.on()
            && kept
                .record
                .locks
                .iter()
                .any(|l| l.on && l.machine == w.machines[0].id().to_string()),
        "the laptop kept the carry it signed"
    );
    assert!(
        add_link::Kept::read(&b).unwrap().locks.on(),
        "studio is locked from its first start"
    );
    assert!(w.learn_at(&b), "and stays so on its server's first read");
    // The registry serves the records again, the laptop's carry with them,
    // and the person unlocks at the desk.
    w.stand_in("POST", "/_records/hostile?act=release&kind=approver_pins");
    assert!(w.locked_afresh(), "the laptop's carry is published");
    let (ok, said) = b10_join_at_terminal(&w, 2, &["link"], false);
    assert!(ok, "{said}");
    assert!(
        !add_link::Kept::read(&w.adding(2).home).unwrap().locks.on() && !w.locked_afresh(),
        "lifted at the desk and read afresh"
    );
    assert!(!w.learn_at(&b), "lifted on studio");
    assert!(!w.learn_on(0), "and on the laptop");
}

/// To-do 10619423892's review, M2: a registry that names another person
/// to both sides of a pairing (its `GET /v1/key`) gets no unlocked
/// machine. The carry, verified for that person, would lock nothing, so
/// the server, which holds lock mode, refuses the add rather than seal it.
#[test]
fn lc_hostile_a_registry_naming_another_person_adds_no_unlocked_machine() {
    let w = world::World::new(world::Pinned::Yes);
    w.stand_in("POST", "/_records/hostile?act=withhold&kind=approver_pins");
    assert!(b10_join_at_terminal(&w, 1, &["code"], false).0);
    w.stand_in("POST", "/_key/hostile?user_id=usr_0123456789abcdef01234567");
    let (ok, said, b) = lc_studio_added_by(&w, 1, false);
    assert!(
        !ok && said.contains("would not lock the new machine"),
        "{said}"
    );
    assert!(
        !w.listed().iter().any(|(_, name)| name == "studio"),
        "nothing added: {:?}",
        w.listed()
    );
    assert!(
        gruntas_client::keystore::Keystore::new(&b)
            .user_keys()
            .unwrap()
            .is_none(),
        "studio holds no user key"
    );
}
