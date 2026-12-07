//! The scenarios over `device::Browser`, natively: every rule the module has,
//! without JavaScript. `tests/wasm.rs` runs the same ones in WebAssembly.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use common::Api;
use gruntas_core::device_chain::SignedEntry;
use gruntas_core::e2e;
use gruntas_wasm::device::{Browser, CommandRequest, KeyWraps, ListEntry};
use serde_json::Value;

struct Native(Browser);

fn v<T: serde::Serialize>(r: Result<T, String>) -> Result<Value, String> {
    r.and_then(|x| serde_json::to_value(x).map_err(|e| e.to_string()))
}

impl Api for Native {
    fn new(origin: &str) -> Result<Self, String> {
        Browser::new(origin).map(Native)
    }
    fn load_slot(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        self.0.load_slot(slot, bytes)
    }
    fn take_writes(&mut self) -> Vec<(String, Option<Vec<u8>>)> {
        self.0.take_writes().into_iter().map(|w| (w.slot.to_string(), w.bytes.map(|b| b.to_vec()))).collect()
    }
    fn state(&mut self) -> Result<Value, String> {
        v(self.0.state())
    }
    fn pair_start(&mut self, name: &str, os: &str, user: &str, a: &str, code: &str) -> Result<Vec<u8>, String> {
        self.0.pair_start(name, os, user, a, code)
    }
    fn pair_receive_spake(&mut self, m: &[u8]) -> Result<Vec<u8>, String> {
        self.0.pair_receive_spake(m)
    }
    fn pair_receive_reply(&mut self, m: &[u8]) -> Result<Value, String> {
        v(self.0.pair_receive_reply(m))
    }
    fn pair_acknowledge(&mut self) -> Result<Vec<u8>, String> {
        self.0.pair_acknowledge()
    }
    fn pair_cancel(&mut self) {
        self.0.pair_cancel()
    }
    fn adopt_device_list(&mut self, entries: &[SignedEntry]) -> Result<Value, String> {
        let list: Vec<ListEntry> = entries.iter().map(|e| ListEntry { entry: e2e::hex(&e.bytes), signatures: e2e::hex(&e.signatures_bytes()) }).collect();
        v(self.0.adopt_device_list(&list))
    }
    fn adopt_key_generation(&mut self, wraps: Value) -> Result<Value, String> {
        let wraps: KeyWraps = serde_json::from_value(wraps).map_err(|e| e.to_string())?;
        v(self.0.adopt_key_generation(&wraps))
    }
    fn open_presence(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String> {
        v(self.0.open_presence(host, sealed))
    }
    fn open_board(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String> {
        v(self.0.open_board(host, sealed))
    }
    fn open_answer(&mut self, command: &str, host: &str, sealed: &[u8]) -> Result<Value, String> {
        v(self.0.open_answer(command, host, sealed))
    }
    fn open_answer_record(&mut self, command: &str, host: &str, sealed: &[u8]) -> Result<Value, String> {
        v(self.0.open_answer_record(command, host, sealed))
    }
    fn sign_request(&mut self, method: &str, target: &str, now: i64) -> Result<Value, String> {
        v(self.0.sign_request(method, target, now))
    }
    fn sign_telegram_binding(&mut self, user: &str, init_data: &str, now: i64) -> Result<Value, String> {
        v(self.0.sign_telegram_binding(user, init_data, now))
    }
    fn seal_host_command(&mut self, user: &str, to: &str, command: Value, now: i64) -> Result<Value, String> {
        let command: CommandRequest = serde_json::from_value(command).map_err(|e| e.to_string())?;
        v(self.0.seal_host_command(user, to, &command, now))
    }
    fn approve(&mut self, seed: &[u8], act: Value, epoch: u64) -> Result<Value, String> {
        let act = serde_json::from_value(act).map_err(|e| e.to_string())?;
        v(self.0.approve(seed, &act, epoch))
    }
    fn publish_approval_key(&mut self, user: &str, seed: &[u8]) -> Result<Value, String> {
        v(self.0.publish_approval_key(user, seed))
    }
    fn record_write(&mut self, user: &str, sealed: Option<&[u8]>, revision: u64, write: Value, seed: &[u8], now: i64) -> Result<Value, String> {
        let write = serde_json::from_value(write).map_err(|e| e.to_string())?;
        v(self.0.record_write(user, sealed, revision, &write, (!seed.is_empty()).then_some(seed), now))
    }
    fn permission_input_hash(&self, session: &str, tool: &str, input: Value) -> Result<String, String> {
        gruntas_core::permission::input_hash(session, tool, &input)
    }
    fn approval_key_put(&mut self, user: &str, seed: &[u8], record: Option<(&[u8], u64)>) -> Result<Value, String> {
        v(self.0.approval_key_put(user, seed, record, common::NOW))
    }
    fn open_assistant(&mut self, user: &str, record: Option<(&[u8], u64)>, notebook: Option<(&[u8], u64)>) -> Result<Value, String> {
        v(self.0.open_assistant(user, record, notebook, common::NOW))
    }
    fn lock(&mut self) {
        self.0.lock()
    }
}

macro_rules! scenarios {
    ($($name:ident),* $(,)?) => { $( #[test] fn $name() { common::$name::<Native>() } )* };
}

scenarios!(
    pairs_keeps_and_opens,
    unpaired_does_nothing,
    pairing_steps_are_in_order_and_codes_are_used_up,
    a_paired_browser_does_not_pair_again,
    lock_wipes_and_the_slots_restore,
    signs_only_the_allowed_requests_over_the_registrys_lines,
    signs_a_telegram_binding_as_the_put_that_binds_it,
    host_commands_are_built_sealed_and_signed_here,
    a_rotation_is_taken_up_only_as_the_list_commits_to_it,
    a_removed_browser_is_told_so,
    a_reply_that_does_not_check_is_refused_and_kept_nowhere,
    a_pairing_is_ended_by_what_changes_under_it,
    approves_as_the_shared_vectors_say,
    hashes_a_permission_input_as_the_shared_vectors_say,
    publishes_its_approval_key_signed_by_its_device,
    writes_the_assistant_record_with_attribution,
    opens_the_assistants_epoch_and_recommendations,
    puts_its_approval_key_into_the_persons_record,
);

/// The signing input is the registry client's, byte for byte: gruntas-api's
/// own `signing_input` over methods, targets, bodies and origins, and the line
/// its own test holds it to.
#[test]
fn the_signing_input_is_the_registrys_lines() {
    use gruntas_wasm::device::signing_input;
    let device = "0123456789abcdef0123456789abcdef";
    for (method, target, at, body, origin) in [
        ("GET", "/v1/sessions/x/relay_ticket?device=ab&env=production", "1790000000000", &b""[..], "https://api.gruntas.com"),
        ("POST", "/v1/users/u/devices/ab/commands", "1790000000001", br#"{"command":{"id":"x","sealed":"00"}}"#, "http://api.gruntas.localhost:3000"),
        ("GET", "/v1/users/u/devices?after=3", "1", &[0u8, 255, 10][..], "https://[::1]:4000"),
    ] {
        assert_eq!(signing_input(method, target, at, body, device, origin), gruntas_api::client::signing_input(method, target, at, body, device, origin));
    }
    let lines = String::from_utf8(signing_input("GET", "/v1/sessions/x/relay_ticket?device=ab&env=production", "1790000000000", b"", device, "https://api.gruntas.com")).unwrap();
    assert_eq!(
        lines,
        "krowk/registry/v2\nGET\n/v1/sessions/x/relay_ticket?device=ab&env=production\n1790000000000\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n0123456789abcdef0123456789abcdef\nhttps://api.gruntas.com"
    );
    assert!(gruntas_wasm::device::REGISTRY_LABEL == gruntas_api::client::REGISTRY_V2_LABEL);
}

/// The allowlist is the four routes D4 names and nothing more.
#[test]
fn the_allowlist_is_the_routes_the_key_origin_reads() {
    let me = "0123456789abcdef0123456789abcdef";
    let host = "fedcba9876543210fedcba9876543210";
    let cid = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
    use gruntas_wasm::device::allowed;
    assert!(allowed("GET", "/v1/users/u1/devices", me));
    assert!(allowed("GET", "/v1/users/u1/devices?after=3", me));
    assert!(allowed("GET", &format!("/v1/users/u1/devices/{me}/key"), me));
    assert!(allowed("GET", &format!("/v1/users/u1/devices/{host}/commands/{cid}"), me));
    assert!(allowed("GET", &format!("/v1/users/u1/devices/{host}/commands/{cid}/answer_record"), me));
    assert!(!allowed("POST", "/v1/users/u1/devices", me), "a POST is made by seal_host_command alone");
    assert!(!allowed("GET", &format!("/v1/users/u1/devices/{host}/key"), me), "only this browser's own key");
    assert!(!allowed("GET", "/v1/users/u1/devices/x/commands/y", me));
    assert!(!allowed("GET", "/v1/users/u 1/devices", me));
    assert!(!allowed("GET", "/v1/users/u1/devices/", me));
    // The inbox's reads (the Telegram spec, D15): a machine's board.
    assert!(allowed("GET", &format!("/v1/users/u1/devices/{host}/status_board"), me));
    // The Mini App's Gruntas tab's reads (Telegram spec D8, D9).
    assert!(allowed("GET", "/v1/users/u1/records/assistantV2", me));
    assert!(allowed("GET", "/v1/users/u1/records/notebook", me));
    assert!(allowed("GET", "/v1/users/u1/ring_preferences", me));
    // The approval keys, which the desktop inbox adds its own to (TG10).
    assert!(allowed("GET", "/v1/users/u1/records/approvalKeys", me));
    assert!(!allowed("GET", "/v1/users/u1/records/assistant", me));
    assert!(!allowed("GET", "/v1/users/u1/records/assistantV2?known=3", me));
    assert!(!allowed("PUT", "/v1/users/u1/ring_preferences", me), "a PUT is made by sign_preferences alone");
    assert!(!allowed("PUT", "/v1/users/u1/telegram_binding", me), "a PUT is made by sign_telegram_binding alone");
    assert!(!allowed("GET", "/v1/users/u1/sessions", me));
}
