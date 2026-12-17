//! Adding a machine by link (Onboarding 2 spec, list B): the slice tests
//! and the hostile-registry cases (R-ONB2-19) that list B's tickets make
//! pass, landed pending by B01 against its contract
//! (`gruntas_core::add_machine`). Each ticket un-skips its own and fills in
//! the body; B11 leaves none pending. The browser's slices (B06–B09) are
//! pending in `web/keys/test/add.test.mjs`.

#![allow(clippy::panic)]

fn pending(ticket: &str) -> ! {
    panic!("pending {ticket}: see the ignore reason")
}

// ------------------------------------------------- B03: the adding machine

#[test]
#[ignore = "pending B03: on the stand-in, an approved request adds B under its final name, and B's keyless sign-in is approved (OC01)"]
fn b03_an_approved_request_adds_b_and_approves_its_sign_in() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: a forged, expired or unpinned approval, or one at remote off or under lock mode, adds nothing and opens no sign-in"]
fn b03_a_forged_expired_or_unpinned_approval_does_nothing() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: two online machines open the order, both claim, and B is added once"]
fn b03_two_online_machines_add_b_once() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: the person's machines' signed approver pins travel in a record of their own, sealed to the person, and every machine reads them into add_machine::Pins"]
fn b03_pins_travel_to_every_machine() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: a machine writes Seen durably before it answers B's hello, so an order replayed after a failed pairing or a restart gives no second pairing"]
fn b03_seen_is_durable_before_the_pairing() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: A approves only the keyless sign-in bound to the keys B's MAC covered; a sign-in request the registry swapped is not approved"]
fn b03_a_swapped_sign_in_is_not_approved() {
    pending("B03")
}

#[test]
#[ignore = "pending B03: every other machine toasts '<name> joined · approved in <browser> on <machine>  [r] remove', and r removes B and rotates the user key"]
fn b03_the_toast_shows_and_r_removes_b_and_rotates_the_key() {
    pending("B03")
}

// ------------------------------------------------ B05: the browser's wasm
//
// Made pass by B06, which took B05 in, where the module's tests live:
// `crates/gruntas-wasm/tests/common/mod.rs` (`b05_the_add_act_signs_as_the_
// shared_vectors_say`, `b05_an_add_is_sealed_to_a_machine_only`), run
// natively and in WebAssembly (`make wasm-test`), and the allowlist,
// `crates/gruntas-wasm/tests/exports.rs` and `scripts/check_wasm.mjs`.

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

/// Built by B09 (D11): the person's list with a machine (`host`) and a
/// kit, a browser added to it, and the restore blob that browser sealed at
/// its pairing under the approval seed `seed`, over the list's head then.
#[cfg(feature = "harness")]
mod restore {
    use gruntas_client::device_chain::{Change, Chain, Kind, SignedEntry, Subject};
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
            Dev { key: DeviceKey::generate(), signing: SigningKey::generate() }
        }
        pub fn subject(&self, kind: Kind, name: &str) -> Subject {
            Subject { kind, name: name.into(), os: "linux".into(), device: self.key.public(), signing: self.signing.public() }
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
            let (chain, first) = Chain::start(host.subject(Kind::Device, "studio"), &host.signing, Some((kit.subject(Kind::Recovery, "kit"), &kit.signing)), T).unwrap();
            let (next, added) = chain.batch(&first.newest, vec![Change::Add(browser.subject(Kind::Browser, "Firefox on Linux"))], host.key.id(), &host.signing, T + 1).unwrap();
            let entries = [first.entries.clone(), added.entries].concat();
            let keys = UserKeys::new(added.newest, added.links).unwrap();
            let contents = Contents { person: PERSON.into(), account: None, device: DeviceKey::from_secret(&browser.key.secret_bytes()[..]).unwrap(), signing: SigningKey::from_secret(&browser.signing.secret_bytes()[..]).unwrap(), keys: UserKeys::new(keys.newest().clone(), Vec::new()).unwrap(), root: next.root(), head: next.head() };
            let blob = contents.seal(&BlobKey::from_seed(seed).unwrap()).unwrap();
            World { host, chain: next, keys, before: first.entries, entries, blob }
        }

        /// Whether a fresh browser restores from `blob` with `seed` and the list `entries`, or why not.
        pub fn restore(seed: &[u8], blob: &[u8], entries: &[SignedEntry]) -> Result<(), String> {
            Contents::open(&BlobKey::from_seed(seed)?, blob)?.chain(entries).map(|_| ())
        }
    }
}

#[test]
#[cfg(feature = "harness")]
fn b11_hostile_a_swapped_or_rolled_back_blob() {
    use gruntas_client::device_chain::{Change, Kind};
    use restore::{Dev, World, T};
    let seed = [0x42u8; 32];
    let w = World::new(&seed);
    assert!(World::restore(&seed, &w.blob, &w.entries).is_ok(), "the honest blob and list restore");
    // Swapped: another browser's or another person's blob served under this
    // passkey's credential id opens with nothing this passkey gives.
    let theirs = World::new(&[0x99; 32]);
    assert!(World::restore(&seed, &theirs.blob, &theirs.entries).is_err(), "another passkey's blob");
    assert!(World::restore(&seed, &theirs.blob, &w.entries).is_err());
    // Its own blob with another person's list: another root.
    assert!(World::restore(&seed, &w.blob, &theirs.entries).unwrap_err().contains("device_list_reset"));
    // A list rolled back below the head the blob sealed, or forked at it.
    assert!(World::restore(&seed, &w.blob, &w.before).unwrap_err().contains("device_list_refused"), "rolled back");
    let first = gruntas_client::device_chain::Chain::verify(&w.before, None).unwrap();
    let other = Dev::new();
    let (_, fork) = first.batch(&w.keys.open(1).unwrap(), vec![Change::Add(other.subject(Kind::Device, "laptop"))], w.host.key.id(), &w.host.signing, T + 1).unwrap();
    let forked = [w.before.clone(), fork.entries].concat();
    assert!(World::restore(&seed, &w.blob, &forked).unwrap_err().contains("device_list_refused"), "forked at the sealed head");
    // A blob sealing an older head, served with today's list where the
    // browser is gone: restores nothing.
    let me = w.chain.devices().iter().find(|d| d.kind == Kind::Browser).unwrap().clone();
    let (_, removed) = w.chain.batch(w.keys.newest(), vec![Change::Remove(gruntas_client::device_chain::Subject::of(&me))], w.host.key.id(), &w.host.signing, T + 2).unwrap();
    let today = [w.entries.clone(), removed.entries].concat();
    assert!(World::restore(&seed, &w.blob, &today).unwrap_err().contains("device_removed"));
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
#[cfg(feature = "harness")]
fn b11_hostile_a_forged_or_withheld_blob() {
    use gruntas_client::add_machine::{AddMachine, Order, RequestKind};
    use gruntas_client::approval::ApprovalKey;
    use gruntas_client::device_chain::Kind;
    use gruntas_client::pairing::PairingCode;
    use restore::{World, PERSON};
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
        assert!(World::restore(&seed, b, &w.entries).is_err(), "{} bytes", b.len());
    }
    // And an approver rebuilt from no blob opens nothing at a machine: an
    // order sealed by a browser key the list doesn't hold is refused.
    let act = AddMachine { person: PERSON.into(), request: "7k2m9x4hq3n8d".into(), kind: RequestKind::Machine, key_hash: "bjy552dv0q9pbbhj".into(), name: "studio-mac".into(), os: "macOS".into(), expires: "2026-12-16T10:10:00Z".into() };
    let approval = act.approve(&ApprovalKey::from_seed(&seed).unwrap()).unwrap();
    let browser = w.chain.devices().iter().find(|d| d.kind == Kind::Browser).unwrap().id();
    let order = Order::new(act, approval, PairingCode::parse("ab3dk7pq").unwrap()).seal("c1", &browser, &w.host.key.id(), &w.chain, &w.keys).unwrap();
    let stranger = gruntas_client::e2e::DeviceKey::generate().id();
    assert!(Order::open(&order, "c1", &stranger, &w.host.key.id(), &w.keys, &w.chain).is_err(), "not from a browser on the list");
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
