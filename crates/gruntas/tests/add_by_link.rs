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
