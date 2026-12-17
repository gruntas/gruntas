//! Adding a machine by link (Onboarding 2 spec, list B): the slice tests
//! and the hostile-registry cases (R-ONB2-19) that list B's tickets make
//! pass, landed pending by B01 against its contract
//! (`gruntas_core::add_machine`). Each ticket un-skips its own and fills in
//! the body; B11 leaves none pending. The browser's slices (B06–B09) are
//! pending in `web/keys/test/add.test.mjs`.

#![cfg(all(feature = "harness", unix))]
#![allow(clippy::panic)]

#[path = "add_by_link/world.rs"]
mod world;

use gruntas_client::add_machine::AddMachine;
use gruntas_client::device_chain::{Change, Subject};

fn pending(ticket: &str) -> ! {
    panic!("pending {ticket}: see the ignore reason")
}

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
    assert!(w.listed().iter().any(|(id, name)| *id == b.id() && name == "laptop-2"), "B is on the list: {:?}", w.listed());
    assert!(!b.collect(&w.url).is_empty(), "B's sign-in was approved, and B collects its key");
}

/// D9: a forged, expired or unpinned approval, or one at `remote off` or
/// under lock mode, adds nothing, opens no pairing and approves no
/// sign-in.
#[test]
fn b03_a_forged_expired_or_unpinned_approval_does_nothing() {
    let w = world::World::new(world::Pinned::Yes);
    let refused = |w: &world::World, b: &world::NewMachine, act: &AddMachine, approval: &gruntas_client::approval::Approval, code: &str| {
        // A server of its own each time: it takes up, again, the orders
        // before, which are refused as they were, and this one last.
        let host = w.host(0);
        let ids = w.order(act, approval, &b.code, &[0]);
        w.deliver(0, &host);
        assert_eq!(world::outcome_of(&host, &ids[0]), code);
        assert!(!w.listed().iter().any(|(id, _)| *id == b.id()), "nothing added");
        assert_eq!(b.pairing(&w.url).unwrap_err().code(), "no_pairing", "no pairing opened");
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
    refused(&w, &b, &act, &act.approve(&stranger).unwrap(), "approval_not_pinned");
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
    assert_eq!(w.listed().iter().filter(|(id, _)| *id == b.id()).count(), 1, "added once");
}

/// D9: a pin one machine signed at its terminal travels in the
/// `approver_pins` record, sealed to the person, and another machine that
/// pinned nothing itself adds B on it.
#[test]
fn b03_pins_travel_to_every_machine() {
    let w = world::World::new(world::Pinned::Yes);
    let (chain, keys) = w.list();
    let record = gruntas_harness::sync::add_link::read_record(&w.machines[1].client(&w.url), &w.person, &keys, &chain).unwrap();
    let verified = record.verified(&w.person, &chain);
    assert_eq!(verified.pins.len(), 1);
    assert_eq!(verified.pins[0].machine, w.machines[0].id().to_string(), "the laptop's pin, read by the server");
    assert!(gruntas_harness::sync::remote::pins(&w.adding(1).sessions).is_empty(), "the server pinned nothing at its terminal");
    let host = w.host(1);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[1]);
    w.deliver(1, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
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
    assert!(gruntas_harness::sync::add_link::Kept::read(&w.adding(0).home).unwrap().seen.contains(&act.request), "seen before the hello");
    // B never answers: the pairing fails.
    assert_eq!(world::outcome(&host), "failed");
    // Delivered again, to this run and to the machine restarted.
    let restarted = w.host(0);
    w.deliver(0, &restarted);
    assert_eq!(world::outcome(&restarted), "seen");
    assert!(b.pairing(&w.url).is_err_and(|e| e.code() == "pairing_gone"), "the one pairing ended, and no other opened");
    assert!(!w.listed().iter().any(|(id, _)| *id == b.id()));
}

/// OC01: A approves the sign-in for B's device alone; a sign-in the
/// registry swapped in is collected by nobody but B, so its maker gets no
/// key.
#[test]
fn b03_a_swapped_sign_in_is_not_approved() {
    let w = world::World::new(world::Pinned::Yes);
    let thief = w.new_machine("thief", "Linux");
    w.stand_in("POST", &format!("/_pairing_links/hostile?sign_in={}", thief.sign_in));
    let host = w.host(0);
    let b = w.new_machine("studio", "macOS");
    let joining = b.join(&w.url);
    let act = w.approve(&b);
    w.order(&act, &w.sign(&act), &b.code, &[0]);
    w.deliver(0, &host);
    assert_eq!(world::outcome(&host), "added");
    joining.join().unwrap().unwrap();
    assert!(thief.collect_now(&w.url).is_none(), "the swapped sign-in gives its maker no key");
    assert!(b.collect_now(&w.url).is_none(), "and B's own was not approved for anyone else either");
}

/// D10, CLI language D12: every other machine toasts the add, naming the
/// browser that approved it and the machine that added it, with the one
/// command that removes it; removing it rotates the user key away from it.
#[test]
fn b03_the_toast_shows_and_removing_rotates_the_key() {
    use gruntas_harness::sync::joins::Watcher;
    let w = world::World::new(world::Pinned::Yes);
    let shown: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let into = shown.clone();
    let mut watcher = Watcher::new(None, Box::new(move |l| into.lock().unwrap().push(l.to_string())));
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
    assert_eq!(toast, "! studio joined · approved in Safari on laptop\n→ Not you? Remove it:\n    gruntas machines remove studio");
    world::golden("toast-joined-by-link", &format!("{toast}\n"));
    // Removed as `gruntas machines remove studio` removes it: the key
    // rotates, and no wrap of the new one reaches it.
    let user = w.user();
    let added = chain.devices().iter().find(|d| d.id() == b.id()).unwrap().clone();
    let (next, batch) = chain.batch(&user, vec![Change::Remove(Subject::of(&added))], w.machines[0].id(), &w.machines[0].sk(), world::now()).unwrap();
    assert_eq!(next.generation(), chain.generation() + 1, "the key rotates");
    assert!(!batch.wraps.iter().any(|(d, _)| *d == b.id()), "and is never wrapped to the removed machine");
    assert!(!next.devices().iter().any(|d| d.id() == b.id()));
}

// ------------------------------------------------ B05: the browser's wasm

#[test]
#[ignore = "pending B05: the wasm module signs an AddMachine act as fixtures/add_machine_vectors.json says"]
fn b05_the_wasm_module_signs_as_the_vectors_say() {
    pending("B05")
}

#[test]
#[ignore = "pending B05: the wasm module seals an add's order to a machine only, and the allowlist test names the new act and command and nothing else"]
fn b05_the_wasm_module_seals_the_order_to_a_machine_only() {
    pending("B05")
}

// ---------------------------------------------------- B04: the new machine

#[test]
#[ignore = "pending B04: on the stand-in, B prints the link, a scripted approval through B03 joins it, and B prints the account and its name"]
fn b04_b_prints_the_link_joins_and_names_the_account() {
    pending("B04")
}

#[test]
#[ignore = "pending B04: headless prints the link and QR; with nothing online the machines are named; at expiry, the one line"]
fn b04_headless_nothing_online_and_expiry_screens() {
    pending("B04")
}

#[test]
#[ignore = "pending B04: a closed stdin is never read"]
fn b04_closed_stdin_is_never_read() {
    pending("B04")
}

// ------------------------------------------------------ B10: the agent path

#[test]
#[ignore = "pending B10: ssh://user@host[:port], user@host, an ssh alias and a Tailscale name are each parsed"]
fn b10_each_address_form_is_parsed() {
    pending("B10")
}

#[test]
#[ignore = "pending B10: an unattended agent gets the add link, and an approval through it adds the host"]
fn b10_an_unattended_agent_gets_the_link() {
    pending("B10")
}

#[test]
#[ignore = "pending B10: gruntas config set join code at a terminal turns lock mode on (Locks::lock) and back off (Locks::unlock); off a terminal it is refused; under it an approval is refused in one line; removing a machine carries its open locks (Locks::carry), also when the remover never saw them"]
fn b10_lock_mode_is_set_at_a_terminal_and_refuses_approvals() {
    pending("B10")
}

// ------------------------------------- B11: hostile registry (R-ONB2-19)
//
// Each through the devregistry stand-in misbehaving on purpose: no device
// is added, nothing sealed opens, and each machine gives at most one guess
// at the code.

#[test]
#[ignore = "pending B11: a forged or swapped request (another key hash, name or OS than B's MAC covers) adds no device"]
fn b11_hostile_a_forged_or_swapped_request() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a replayed approval or order (same request, again or to another machine) adds no second device"]
fn b11_hostile_a_replayed_approval() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a withheld approval, claim or lock-mode record adds nothing and never turns lock mode off"]
fn b11_hostile_withheld_records() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a forged claim, or each machine handed its own claim, adds B once"]
fn b11_hostile_a_forged_or_split_claim() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a sealed order moved to another id, machine or person does not open"]
fn b11_hostile_a_moved_sealed_order() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a restore blob swapped, or sealing a rolled-back list head, restores nothing"]
fn b11_hostile_a_swapped_or_rolled_back_blob() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a withheld request, order or chain adds nothing, and B says so at expiry"]
fn b11_hostile_withheld_request_order_or_chain() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a pin replayed from a removed machine, for a key since republished, or for another person pins nothing; an approvalKeys record swapped for an unpinned browser's, or rolled back to a since-replaced key (held by the record's revision pin), approves nothing"]
fn b11_hostile_pins() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: lock mode survives a daemon restart (Locks kept on disk) and its signer's removal (Locks::carry on removal, also by a remover the registry withheld the lock from), a removed machine's records never count, a carry taken after its unlock re-locks once (fail-safe, the stated limit), take is fed every record read so delivery order can't hold a lock, a machine whose Locks file is lost and its records withheld is the stated limit, and a machine never handed it is the stated limit"]
fn b11_hostile_lock_mode() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: an order sealed under an older user-key generation, or said to be from a removed browser, does not open"]
fn b11_hostile_stale_orders() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a claim signed by a removed or unlisted machine, or a machine's own claim for another act, acts on nothing"]
fn b11_hostile_claims() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a replayed pairing request (an old one shown to the browser again) adds nothing: its act is expired or its request seen"]
fn b11_hostile_a_replayed_request() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a machine's old claim replayed for a re-approval of the same request acts on nothing (the request is seen)"]
fn b11_hostile_a_replayed_claim() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a forged or withheld restore blob restores no approver and opens nothing"]
fn b11_hostile_a_forged_or_withheld_blob() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a forged or rolled-back device list adds no device and pins no approver"]
fn b11_hostile_a_forged_chain() {
    pending("B11")
}

#[test]
#[ignore = "pending B11: a registry posing as B or as A gets at most one guess at the code per machine"]
fn b11_hostile_one_guess_per_machine() {
    pending("B11")
}
