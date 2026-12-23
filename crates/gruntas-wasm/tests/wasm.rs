//! The scenarios over the exported `BrowserDevice`, in WebAssembly under
//! `wasm-bindgen-test`: the module itself, its crypto and its bridge, run
//! through the same pairing, opening, signing and sealing the native tests
//! run (`make wasm-test`). The core's own vectors (RFC 9180's HPKE vector,
//! the SPAKE2 ones, the pairing payload's checks) run beside them in
//! WebAssembly: their test files are `wasm_bindgen_test` there.
#![cfg(target_arch = "wasm32")]

mod common;

use common::Api;
use gruntas_core::device_chain::SignedEntry;
use gruntas_core::e2e;
use gruntas_wasm::BrowserDevice;
use js_sys::{Array, Reflect, Uint8Array};
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;

struct Wasm(BrowserDevice);

/// A thrown error as its words: the module's message is in its `Debug`.
fn words(e: impl Into<JsValue>) -> String {
    format!("{:?}", e.into())
}

fn json(v: JsValue) -> Value {
    serde_wasm_bindgen::from_value(v).unwrap()
}

fn field(v: &JsValue, name: &str) -> JsValue {
    Reflect::get(v, &name.into()).unwrap()
}

impl Api for Wasm {
    fn new(origin: &str) -> Result<Self, String> {
        BrowserDevice::new(origin).map(Wasm).map_err(words)
    }
    fn load_slot(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        self.0.load_slot(slot, bytes).map_err(words)
    }
    fn take_writes(&mut self) -> Vec<(String, Option<Vec<u8>>)> {
        let writes: Array = self.0.take_writes().unwrap().unchecked_into();
        writes
            .iter()
            .map(|w| {
                let bytes = field(&w, "bytes");
                (
                    field(&w, "slot").as_string().unwrap(),
                    (!bytes.is_null()).then(|| bytes.unchecked_into::<Uint8Array>().to_vec()),
                )
            })
            .collect()
    }
    fn state(&mut self) -> Result<Value, String> {
        self.0.state().map(json).map_err(words)
    }
    fn pair_start(
        &mut self,
        name: &str,
        os: &str,
        user: &str,
        a: &str,
        code: &str,
    ) -> Result<Vec<u8>, String> {
        self.0
            .pair_start(name, os, user, a, code, None)
            .map_err(words)
    }
    fn pair_start_with_approval(
        &mut self,
        name: &str,
        os: &str,
        user: &str,
        a: &str,
        code: &str,
        seed: &[u8],
    ) -> Result<Vec<u8>, String> {
        self.0
            .pair_start(name, os, user, a, code, Some(seed.to_vec()))
            .map_err(words)
    }
    fn pair_receive_spake(&mut self, m: &[u8]) -> Result<Vec<u8>, String> {
        self.0.pair_receive_spake(m).map_err(words)
    }
    fn pair_receive_reply(&mut self, m: &[u8]) -> Result<Value, String> {
        self.0.pair_receive_reply(m).map(json).map_err(words)
    }
    fn pair_acknowledge(&mut self) -> Result<Vec<u8>, String> {
        self.0.pair_acknowledge().map_err(words)
    }
    fn pair_cancel(&mut self) {
        self.0.pair_cancel()
    }
    fn sign_restore_blob(&mut self, credential_id: &str, now: i64) -> Result<Value, String> {
        self.0
            .sign_restore_blob(credential_id, now as f64)
            .map(json)
            .map_err(words)
    }
    fn sign_restore_reseal(
        &mut self,
        user: &str,
        account: Option<&str>,
        seed: &[u8],
        credential_id: &str,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .sign_restore_reseal(
                user,
                account.map(str::to_owned),
                &mut seed.to_vec(),
                credential_id,
                now as f64,
            )
            .map(json)
            .map_err(words)
    }
    fn restore_open(&mut self, seed: &[u8], sealed: &[u8]) -> Result<Value, String> {
        self.0
            .restore_open(&mut seed.to_vec(), sealed)
            .map(json)
            .map_err(words)
    }
    fn restore_finish(
        &mut self,
        entries: &[SignedEntry],
        wraps: Option<Value>,
    ) -> Result<Value, String> {
        let list: Vec<Value> = entries.iter().map(|e| serde_json::json!({"entry": e2e::hex(&e.bytes), "signatures": e2e::hex(&e.signatures_bytes())})).collect();
        self.0
            .restore_finish(to_js(&list), wraps.map_or(JsValue::NULL, |w| to_js(&w)))
            .map(json)
            .map_err(words)
    }
    fn adopt_device_list(&mut self, entries: &[SignedEntry]) -> Result<Value, String> {
        let list: Vec<Value> = entries.iter().map(|e| serde_json::json!({"entry": e2e::hex(&e.bytes), "signatures": e2e::hex(&e.signatures_bytes())})).collect();
        self.0
            .adopt_device_list(to_js(&list))
            .map(json)
            .map_err(words)
    }
    fn adopt_key_generation(&mut self, wraps: Value) -> Result<Value, String> {
        self.0
            .adopt_key_generation(to_js(&wraps))
            .map(json)
            .map_err(words)
    }
    fn open_presence(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String> {
        self.0.open_presence(host, sealed).map(json).map_err(words)
    }
    fn open_board(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String> {
        self.0.open_board(host, sealed).map(json).map_err(words)
    }
    fn open_answer(&mut self, command: &str, host: &str, sealed: &[u8]) -> Result<Value, String> {
        self.0
            .open_answer(command, host, sealed)
            .map(json)
            .map_err(words)
    }
    fn open_answer_record(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<Value, String> {
        self.0
            .open_answer_record(command, host, sealed)
            .map(json)
            .map_err(words)
    }
    fn sign_request(&mut self, method: &str, target: &str, now: i64) -> Result<Value, String> {
        self.0
            .sign_request(method, target, now as f64)
            .map(json)
            .map_err(words)
    }
    fn sign_telegram_binding(
        &mut self,
        user: &str,
        init_data: &str,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .sign_telegram_binding(user, init_data, now as f64)
            .map(json)
            .map_err(words)
    }
    fn sign_preferences(
        &mut self,
        user: &str,
        preferences: Value,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .sign_preferences(user, to_js(&preferences), now as f64)
            .map(json)
            .map_err(words)
    }
    fn seal_host_command(
        &mut self,
        user: &str,
        to: &str,
        command: Value,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .seal_host_command(user, to, to_js(&command), now as f64)
            .map(json)
            .map_err(words)
    }
    fn approve(&mut self, seed: &[u8], act: Value, epoch: u64) -> Result<Value, String> {
        let mut copy = seed.to_vec();
        let r = self
            .0
            .approve(&mut copy, to_js(&act), epoch as f64)
            .map(json)
            .map_err(words);
        assert!(copy.iter().all(|b| *b == 0), "the seed is wiped");
        r
    }
    fn publish_approval_key(&mut self, user: &str, seed: &[u8]) -> Result<Value, String> {
        let mut copy = seed.to_vec();
        let r = self
            .0
            .publish_approval_key(user, &mut copy)
            .map(json)
            .map_err(words);
        assert!(copy.iter().all(|b| *b == 0), "the seed is wiped");
        r
    }
    fn record_write(
        &mut self,
        user: &str,
        sealed: Option<&[u8]>,
        revision: u64,
        write: Value,
        seed: &[u8],
        now: i64,
    ) -> Result<Value, String> {
        let mut copy = seed.to_vec();
        let r = self
            .0
            .record_write(
                user,
                sealed.map(<[u8]>::to_vec),
                revision as f64,
                to_js(&write),
                &mut copy,
                now as f64,
            )
            .map(json)
            .map_err(words);
        assert!(copy.iter().all(|b| *b == 0), "the seed is wiped");
        r
    }
    fn permission_input_hash(
        &self,
        session: &str,
        tool: &str,
        input: Value,
    ) -> Result<String, String> {
        self.0
            .permission_input_hash(session, tool, to_js(&input))
            .map_err(words)
    }
    fn approval_key_put(
        &mut self,
        user: &str,
        seed: &[u8],
        record: Option<(&[u8], u64)>,
    ) -> Result<Value, String> {
        let mut copy = seed.to_vec();
        let r = self
            .0
            .approval_key_put(
                user,
                &mut copy,
                record.map(|(b, _)| b.to_vec()),
                record.map_or(0, |(_, r)| r) as f64,
                common::NOW as f64,
            )
            .map(json)
            .map_err(words);
        assert!(copy.iter().all(|b| *b == 0), "the seed is wiped");
        r
    }
    fn open_assistant(
        &mut self,
        user: &str,
        record: Option<(&[u8], u64)>,
        notebook: Option<(&[u8], u64)>,
    ) -> Result<Value, String> {
        self.0
            .open_assistant(
                user,
                record.map(|(b, _)| b.to_vec()),
                record.map_or(0, |(_, r)| r) as f64,
                notebook.map(|(b, _)| b.to_vec()),
                notebook.map_or(0, |(_, r)| r) as f64,
                common::NOW as f64,
            )
            .map(json)
            .map_err(words)
    }
    fn names_open(
        &mut self,
        user: &str,
        kept: Option<(&[u8], u64)>,
        record: Option<(&[u8], u64)>,
        tailscale: Value,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .names_open(
                user,
                kept.map(|(b, _)| b.to_vec()),
                kept.map_or(0, |(_, r)| r) as f64,
                record.map(|(b, _)| b.to_vec()),
                record.map_or(0, |(_, r)| r) as f64,
                to_js(&tailscale),
                now as f64,
            )
            .map(json)
            .map_err(words)
    }
    fn names_write(
        &mut self,
        user: &str,
        device: &str,
        change: Value,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .names_write(user, device, to_js(&change), now as f64)
            .map(json)
            .map_err(words)
    }
    fn names_retry(&mut self, user: &str, now: i64) -> Result<Value, String> {
        self.0
            .names_retry(user, now as f64)
            .map(json)
            .map_err(words)
    }
    fn approve_add_machine(&mut self, seed: &[u8], act: Value, now: i64) -> Result<Value, String> {
        let mut copy = seed.to_vec();
        let r = self
            .0
            .approve_add_machine(&mut copy, to_js(&act), now as f64)
            .map(json)
            .map_err(words);
        assert!(copy.iter().all(|b| *b == 0), "the seed is wiped");
        r
    }
    fn seal_add_machine(
        &mut self,
        user: &str,
        to: &str,
        act: Value,
        approval: Value,
        code: &str,
        now: i64,
    ) -> Result<Value, String> {
        self.0
            .seal_add_machine(user, to, to_js(&act), to_js(&approval), code, now as f64)
            .map(json)
            .map_err(words)
    }
    fn lock(&mut self) {
        self.0.lock()
    }
}

fn to_js<T: serde::Serialize>(v: &T) -> JsValue {
    v.serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap()
}

macro_rules! scenarios {
    ($($name:ident),* $(,)?) => { $( #[wasm_bindgen_test] fn $name() { common::$name::<Wasm>() } )* };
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
    b05_the_add_act_signs_as_the_shared_vectors_say,
    b05_an_add_is_sealed_to_a_machine_only,
    b06_a_browsers_pairing_carries_its_approval_key_for_the_machine_to_pin,
    b09_a_fresh_browser_restores_from_the_blob_and_approves,
    b09_a_rolled_back_list_is_refused,
    b09_a_removed_browsers_blob_restores_nothing,
    b09_lock_mode_publishes_nothing,
    b09_a_swapped_forged_or_withheld_blob_restores_nothing,
    b09_a_restore_after_a_rotation_takes_up_the_wrap_before_keeping_anything,
    b09_a_restore_and_a_pairing_do_not_interleave,
    b09_a_restoring_browser_signs_nothing_but_its_two_reads,
    b09_an_add_re_seals_the_blob_at_the_head_it_took,
    approves_as_the_shared_vectors_say,
    hashes_a_permission_input_as_the_shared_vectors_say,
    publishes_its_approval_key_signed_by_its_device,
    writes_the_assistant_record_with_attribution,
    opens_the_assistants_epoch_and_recommendations,
    puts_its_approval_key_into_the_persons_record,
    mn05_a_browser_writes_and_refuses_as_the_shared_vectors_say,
    mn05_the_record_is_held_to_its_pin_and_a_conflict_is_made_again_once,
);
