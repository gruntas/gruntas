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
        self.0
            .take_writes()
            .into_iter()
            .map(|w| (w.slot.to_string(), w.bytes.map(|b| b.to_vec())))
            .collect()
    }
    fn state(&mut self) -> Result<Value, String> {
        v(self.0.state())
    }
    fn pair_start(
        &mut self,
        name: &str,
        os: &str,
        user: &str,
        a: &str,
        code: &str,
    ) -> Result<Vec<u8>, String> {
        self.0.pair_start(name, os, user, a, code, None)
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
        self.0.pair_start(name, os, user, a, code, Some(seed))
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
    fn sign_restore_blob(&mut self, credential_id: &str, now: i64) -> Result<Value, String> {
        v(self.0.sign_restore_blob(credential_id, now))
    }
    fn sign_restore_reseal(
        &mut self,
        user: &str,
        account: Option<&str>,
        seed: &[u8],
        credential_id: &str,
        now: i64,
    ) -> Result<Value, String> {
        v(self
            .0
            .sign_restore_reseal(user, account, seed, credential_id, now))
    }
    fn restore_open(&mut self, seed: &[u8], sealed: &[u8]) -> Result<Value, String> {
        v(self.0.restore_open(seed, sealed))
    }
    fn restore_finish(
        &mut self,
        entries: &[SignedEntry],
        wraps: Option<Value>,
    ) -> Result<Value, String> {
        let list: Vec<ListEntry> = entries
            .iter()
            .map(|e| ListEntry {
                entry: e2e::hex(&e.bytes),
                signatures: e2e::hex(&e.signatures_bytes()),
            })
            .collect();
        let wraps: Option<KeyWraps> = wraps
            .map(|w| serde_json::from_value(w).map_err(|e| e.to_string()))
            .transpose()?;
        v(self.0.restore_finish(&list, wraps.as_ref()))
    }
    fn adopt_device_list(&mut self, entries: &[SignedEntry]) -> Result<Value, String> {
        let list: Vec<ListEntry> = entries
            .iter()
            .map(|e| ListEntry {
                entry: e2e::hex(&e.bytes),
                signatures: e2e::hex(&e.signatures_bytes()),
            })
            .collect();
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
    fn open_answer_record(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<Value, String> {
        v(self.0.open_answer_record(command, host, sealed))
    }
    fn sign_request(&mut self, method: &str, target: &str, now: i64) -> Result<Value, String> {
        v(self.0.sign_request(method, target, now))
    }
    fn sign_telegram_binding(
        &mut self,
        user: &str,
        init_data: &str,
        now: i64,
    ) -> Result<Value, String> {
        v(self.0.sign_telegram_binding(user, init_data, now))
    }
    fn sign_preferences(
        &mut self,
        user: &str,
        preferences: Value,
        now: i64,
    ) -> Result<Value, String> {
        let preferences: gruntas_core::ring::Preferences =
            serde_json::from_value(preferences).map_err(|e| e.to_string())?;
        v(self.0.sign_preferences(user, &preferences, now))
    }
    fn seal_host_command(
        &mut self,
        user: &str,
        to: &str,
        command: Value,
        now: i64,
    ) -> Result<Value, String> {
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
    fn record_write(
        &mut self,
        user: &str,
        sealed: Option<&[u8]>,
        revision: u64,
        write: Value,
        seed: &[u8],
        now: i64,
    ) -> Result<Value, String> {
        let write = serde_json::from_value(write).map_err(|e| e.to_string())?;
        v(self.0.record_write(
            user,
            sealed,
            revision,
            &write,
            (!seed.is_empty()).then_some(seed),
            now,
        ))
    }
    fn permission_input_hash(
        &self,
        session: &str,
        tool: &str,
        input: Value,
    ) -> Result<String, String> {
        gruntas_core::permission::input_hash(session, tool, &input)
    }
    fn approval_key_put(
        &mut self,
        user: &str,
        seed: &[u8],
        record: Option<(&[u8], u64)>,
    ) -> Result<Value, String> {
        v(self.0.approval_key_put(user, seed, record, common::NOW))
    }
    fn open_assistant(
        &mut self,
        user: &str,
        record: Option<(&[u8], u64)>,
        notebook: Option<(&[u8], u64)>,
    ) -> Result<Value, String> {
        v(self.0.open_assistant(user, record, notebook, common::NOW))
    }
    fn names_open(
        &mut self,
        user: &str,
        kept: Option<(&[u8], u64)>,
        record: Option<(&[u8], u64)>,
        tailscale: Value,
        now: i64,
    ) -> Result<Value, String> {
        let tailscale = serde_json::from_value(tailscale).map_err(|e| e.to_string())?;
        v(self.0.names_open(user, kept, record, &tailscale, now))
    }
    fn names_write(
        &mut self,
        user: &str,
        device: &str,
        change: Value,
        now: i64,
    ) -> Result<Value, String> {
        let change = serde_json::from_value(change).map_err(|e| e.to_string())?;
        v(self.0.names_write(user, device, change, now))
    }
    fn names_retry(&mut self, user: &str, now: i64) -> Result<Value, String> {
        v(self.0.names_retry(user, now))
    }
    fn approve_add_machine(&mut self, seed: &[u8], act: Value, now: i64) -> Result<Value, String> {
        let act = serde_json::from_value(act).map_err(|e| e.to_string())?;
        v(self.0.approve_add_machine(seed, &act, now))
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
        let act = serde_json::from_value(act).map_err(|e| e.to_string())?;
        let approval = serde_json::from_value(approval).map_err(|e| e.to_string())?;
        v(self
            .0
            .seal_add_machine(user, to, &act, &approval, code, now))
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

/// The signing input is the registry client's, byte for byte: gruntas-api's
/// own `signing_input` over methods, targets, bodies and origins, and the line
/// its own test holds it to.
#[test]
fn the_signing_input_is_the_registrys_lines() {
    use gruntas_wasm::device::signing_input;
    let device = "0123456789abcdef0123456789abcdef";
    for (method, target, at, body, origin) in [
        (
            "GET",
            "/v1/sessions/x/relay_ticket?device=ab&env=production",
            "1790000000000",
            &b""[..],
            "https://api.gruntas.com",
        ),
        (
            "POST",
            "/v1/users/u/devices/ab/commands",
            "1790000000001",
            br#"{"command":{"id":"x","sealed":"00"}}"#,
            "http://api.gruntas.localhost:3000",
        ),
        (
            "GET",
            "/v1/users/u/devices?after=3",
            "1",
            &[0u8, 255, 10][..],
            "https://[::1]:4000",
        ),
    ] {
        assert_eq!(
            signing_input(method, target, at, body, device, origin),
            gruntas_api::client::signing_input(method, target, at, body, device, origin)
        );
    }
    let lines = String::from_utf8(signing_input(
        "GET",
        "/v1/sessions/x/relay_ticket?device=ab&env=production",
        "1790000000000",
        b"",
        device,
        "https://api.gruntas.com",
    ))
    .unwrap();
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
    assert!(allowed(
        "GET",
        &format!("/v1/users/u1/devices/{me}/key"),
        me
    ));
    assert!(allowed(
        "GET",
        &format!("/v1/users/u1/devices/{host}/commands/{cid}"),
        me
    ));
    assert!(allowed(
        "GET",
        &format!("/v1/users/u1/devices/{host}/commands/{cid}/answer_record"),
        me
    ));
    assert!(
        !allowed("POST", "/v1/users/u1/devices", me),
        "a POST is made by seal_host_command alone"
    );
    assert!(
        !allowed("GET", &format!("/v1/users/u1/devices/{host}/key"), me),
        "only this browser's own key"
    );
    assert!(!allowed("GET", "/v1/users/u1/devices/x/commands/y", me));
    assert!(!allowed("GET", "/v1/users/u 1/devices", me));
    assert!(!allowed("GET", "/v1/users/u1/devices/", me));
    // The inbox's reads (the Telegram spec, D15): a machine's board.
    assert!(allowed(
        "GET",
        &format!("/v1/users/u1/devices/{host}/status_board"),
        me
    ));
    // The Mini App's Gruntas tab's reads (Telegram spec D8, D9).
    assert!(allowed("GET", "/v1/users/u1/records/assistantV2", me));
    assert!(allowed("GET", "/v1/users/u1/records/notebook", me));
    assert!(allowed("GET", "/v1/users/u1/ring_preferences", me));
    // The approval keys, which the desktop inbox adds its own to (TG10).
    assert!(allowed("GET", "/v1/users/u1/records/approvalKeys", me));
    // The machine names record, which Settings → Devices edits (MN05).
    assert!(allowed("GET", "/v1/users/u1/records/machine_names", me));
    assert!(
        !allowed("PUT", "/v1/users/u1/records/machine_names", me),
        "a PUT is made by names_write alone"
    );
    assert!(!allowed("GET", "/v1/users/u1/records/assistant", me));
    assert!(!allowed(
        "GET",
        "/v1/users/u1/records/assistantV2?known=3",
        me
    ));
    assert!(
        !allowed("PUT", "/v1/users/u1/ring_preferences", me),
        "a PUT is made by sign_preferences alone"
    );
    assert!(
        !allowed("PUT", "/v1/users/u1/telegram_binding", me),
        "a PUT is made by sign_telegram_binding alone"
    );
    assert!(!allowed("GET", "/v1/users/u1/sessions", me));
}

/// An add link's request (the onboarding-link spec, D7): read, and claimed
/// by a POST; and the approval keys' record, which /add reads to publish
/// this browser's key.
#[test]
fn the_allowlist_reads_and_claims_an_add_links_request() {
    use gruntas_wasm::device::allowed;
    let me = "0123456789abcdef0123456789abcdef";
    assert!(allowed("GET", "/v1/users/u1/records/approvalKeys", me));
    assert!(allowed("GET", "/v1/pairing_links/7k2m9x4hq3n8d", me));
    assert!(allowed("POST", "/v1/pairing_links/7k2m9x4hq3n8d/claim", me));
    assert!(!allowed("POST", "/v1/pairing_links/7k2m9x4hq3n8d", me));
    assert!(
        !allowed("GET", "/v1/pairing_links/7k2m9x4hq3n8", me),
        "a route is 13 symbols"
    );
    assert!(
        !allowed("GET", "/v1/pairing_mailboxes/7k2m9x4hq3n8d", me),
        "a mailbox is the new machine's alone"
    );
}

// ------------------------------------------------------------- the store

mod store {
    use super::Native;
    use super::common::{self, NOW, USER};
    use gruntas_core::e2e;
    use gruntas_core::lists::Choice;
    use gruntas_core::status::Task;
    use gruntas_core::store::fold::{ListRecord, Ruling, Verdict};
    use gruntas_core::store::head::{Head, HeadEntry};
    use gruntas_core::store::session::SessionRecord;
    use gruntas_core::store::{self, IdKey, Kind, Writer, id_key};
    use gruntas_wasm::device::Browser;
    use serde_json::{Value, json};

    const SESSION: &str = "0190f3c2-0000-7000-8000-0000000000bb";
    const AT: &str = "2026-09-21T13:46:40Z";

    fn task() -> Task {
        serde_json::from_value(json!({"id": SESSION, "status": {"state": "TASK_STATE_WORKING", "timestamp": AT}, "metadata": {"https://gruntas.com/a2a/status/v1": {}}})).unwrap()
    }

    fn list(state: &str, rulings: Vec<Ruling>) -> ListRecord {
        serde_json::from_value(json!({
            "list": {"project": "github.com/gruntas/gruntas", "key": "cs09", "title": "Central state", "state": "working", "holder": {"session": SESSION, "since": AT}, "tasks": [], "createdAt": AT, "updatedAt": AT},
            "decisions": [{"id": "d-1", "key": "key-d-1", "project": "github.com/gruntas/gruntas", "list": "cs09", "question": "Which store?", "options": [{"id": "a", "label": "central"}, {"id": "b", "label": "per machine"}], "reversible": true, "openedBy": "0190f3c2-0000-7000-8000-0000000000aa", "openedAt": AT, "state": state}],
            "rulings": rulings,
        }))
        .unwrap()
    }

    fn rec(id: &store::RecordId, kind: Kind, version: u64, sealed: &[u8], at: &str) -> Value {
        json!({"id": id.to_string(), "kind": kind.wire(), "version": version, "updated_at": at, "sealed": e2e::hex(sealed)})
    }

    fn page(records: Vec<Value>, next: u64) -> Vec<u8> {
        json!({"records": records, "removed": [], "next": next, "more": false})
            .to_string()
            .into_bytes()
    }

    /// An answer the registry did not take is not shown Sent: the person
    /// can answer again.
    fn not_taken(b: &mut Browser, list: &str, now: i64) {
        let lost = b
            .store_answer(
                USER,
                list,
                "d-1",
                &Choice::Option("b".into()),
                Some(&[7; 32]),
                None,
                now,
            )
            .unwrap();
        b.store_unsent(&lost.answer).unwrap();
        let view = serde_json::to_value(b.store_view(now).unwrap()).unwrap();
        assert_eq!(
            view["lists"][0]["decisions"][0]["answers"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|p| p["mine"] == true)
                .count(),
            1,
            "only the one sent: {view}"
        );
    }

    /// A reload draws the queued answer the same from the cache alone: the
    /// approval keys are kept with it, so the person's own answer verifies
    /// (D12). The registry serving the same head again with a later time
    /// does not make its machine look up (D8): the head's first receipt
    /// counts.
    fn reloaded(
        mut cold: Browser,
        cache: &[u8],
        host: &str,
        hid: &store::RecordId,
        sealed_head: &[u8],
        now: i64,
    ) {
        let view = serde_json::to_value(cold.store_open(USER, Some(cache), now).unwrap()).unwrap();
        let mine: Vec<&str> = view["lists"][0]["decisions"][0]["answers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["mine"] == true)
            .filter_map(|p| p["state"].as_str())
            .collect();
        assert_eq!(mine, ["queued"], "{view}");
        let later = now + 5 * 60_000;
        let reserved = jiff::Timestamp::from_millisecond(later)
            .unwrap()
            .to_string();
        let view = serde_json::to_value(
            cold.store_feed(
                4,
                &page(vec![rec(hid, Kind::Head, 1, sealed_head, &reserved)], 5),
                later,
            )
            .unwrap(),
        )
        .unwrap();
        let studio = view["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["device"] == host)
            .unwrap();
        assert_eq!(studio["fresh"], false, "{studio}");
    }

    /// CS09: the inbox opens the store from its cache before the network
    /// answers, catches up from the feed, and answers a decision as an
    /// intent its approval key signs, which the fold takes as the person's,
    /// shown Sent, then Queued for the holder's machine, then Accepted.
    #[test]
    fn opens_the_store_from_its_cache_and_answers_as_a_signed_intent() {
        let mut w = common::World::new();
        let (Native(mut b), kept, me) = common::paired::<Native>(&mut w);
        let host = w.host.id();
        let by = Writer {
            device: host,
            signing: &w.host.signing,
            keys: &w.keys,
            current_generation: w.chain.generation(),
        };
        let ids = IdKey::mint();
        let id_sealed = id_key::seal(&ids, USER, 1, &by).unwrap();
        let s = SessionRecord {
            device: host.to_string(),
            published_at: AT.into(),
            task: task(),
        };
        let (sid, sealed_session) = store::session::seal_session(&s, 1, None, &ids, &by).unwrap();
        let h = Head {
            device: host.to_string(),
            published_at: AT.into(),
            records: vec![HeadEntry {
                id: sid.to_string(),
                kind: Kind::Session,
                version: 1,
            }],
        };
        let (hid, sealed_head) = store::head::seal_head(&h, 1, None, &ids, &by).unwrap();
        let lid = ids.list(&ids.canonical_project("github.com/gruntas/gruntas"), "cs09");
        let v1 = list("open", Vec::new());
        let sealed_v1 = store::seal(
            &store::Write {
                kind: Kind::List,
                id: lid,
                version: 1,
                previous: None,
                body: &serde_json::to_vec(&v1).unwrap(),
            },
            &by,
        )
        .unwrap();
        let now = NOW;
        let fresh_at = jiff::Timestamp::from_millisecond(now - 1_000)
            .unwrap()
            .to_string();

        // Before the id key is read, nothing of the store shows.
        let view = serde_json::to_value(b.store_open(USER, None, now).unwrap()).unwrap();
        assert_eq!(
            (view["keyed"].as_bool(), view["cursor"].as_u64()),
            (Some(false), Some(0))
        );
        b.store_keys(Some((&id_sealed, 1)), None, now).unwrap();
        let first = page(
            vec![
                rec(&sid, Kind::Session, 1, &sealed_session.bytes, &fresh_at),
                rec(&hid, Kind::Head, 1, &sealed_head.bytes, &fresh_at),
                rec(&lid, Kind::List, 1, &sealed_v1.bytes, &fresh_at),
            ],
            3,
        );
        let view = serde_json::to_value(b.store_feed(0, &first, now).unwrap()).unwrap();
        assert_eq!(view["cursor"], 3);
        let studio = view["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["device"] == host.to_string())
            .unwrap();
        assert_eq!(
            (
                studio["capable"].as_bool(),
                studio["fresh"].as_bool(),
                studio["board"]["tasks"][0]["id"].as_str()
            ),
            (Some(true), Some(true), Some(SESSION))
        );
        let l = &view["lists"][0];
        assert_eq!(
            (
                l["holderName"].as_str(),
                l["holderOnline"].as_bool(),
                l["decisions"][0]["decision"]["question"].as_str()
            ),
            (Some("studio"), Some(true), Some("Which store?"))
        );

        // A fresh module from the kept slots and the kept cache draws it all
        // before any network answer: the cached id key opens it.
        let cache = b.store_cache().unwrap();
        assert!(
            !String::from_utf8_lossy(&cache).contains("Which store?"),
            "the cache holds sealed bytes only"
        );
        let Native(mut again) = kept.load::<Native>();
        let view =
            serde_json::to_value(again.store_open(USER, Some(&cache), now + 60_000).unwrap())
                .unwrap();
        assert_eq!(
            (
                view["keyed"].as_bool(),
                view["lists"][0]["decisions"][0]["decision"]["id"].as_str()
            ),
            (Some(true), Some("d-1"))
        );
        assert_eq!(
            view["lists"][0]["holderOnline"], false,
            "a head received a minute ago is not fresh"
        );
        // Another person's cache is not used.
        assert_eq!(
            serde_json::to_value(again.store_open("someone-else", Some(&cache), now).unwrap())
                .unwrap()["keyed"],
            false
        );

        // No answer without the passkey or Face ID ceremony's seed: free
        // text, or anything.
        let text = Choice::Text("use the store".into());
        assert!(
            b.store_answer(USER, &lid.to_string(), "d-1", &text, None, None, now)
                .err()
                .unwrap()
                .contains("passkey")
        );
        assert!(
            b.store_answer(
                USER,
                &lid.to_string(),
                "d-1",
                &Choice::Option("a".into()),
                None,
                None,
                now
            )
            .is_err()
        );
        assert!(
            b.store_answer(
                USER,
                &lid.to_string(),
                "d-9",
                &Choice::Option("a".into()),
                Some(&[7; 32]),
                None,
                now
            )
            .is_err(),
            "a decision the list does not hold"
        );
        assert!(
            b.store_answer(
                USER,
                &lid.to_string(),
                "d-1",
                &Choice::Option("z".into()),
                Some(&[7; 32]),
                None,
                now
            )
            .is_err(),
            "an option it does not take"
        );
        let put = b
            .store_answer(
                USER,
                &lid.to_string(),
                "d-1",
                &Choice::Option("a".into()),
                Some(&[7; 32]),
                Some("telegram".into()),
                now,
            )
            .unwrap();
        let put = serde_json::to_value(&put).unwrap();
        assert_eq!(put["request"]["method"], "PUT");
        let target = put["request"]["target"].as_str().unwrap().to_string();
        assert!(target.starts_with(&format!("/v1/users/{USER}/state/records/")));
        let body: Value = serde_json::from_str(put["request"]["body"].as_str().unwrap()).unwrap();
        assert_eq!(
            (
                body["record"]["kind"].as_str(),
                body["record"]["version"].as_u64(),
                body["record"]["replaces"].as_u64(),
                body["record"]["hint"].as_str()
            ),
            (Some("answer"), Some(1), Some(0), Some("none"))
        );
        let progress = |v: &Value| {
            v["lists"][0]["decisions"][0]["answers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["mine"] == true)
                .map(|p| p["state"].as_str().unwrap().to_string())
        };
        let view = serde_json::to_value(b.store_view(now).unwrap()).unwrap();
        assert_eq!(progress(&view).as_deref(), Some("sent"));
        not_taken(&mut b, &lid.to_string(), now);

        // The approval keys the browser takes: its own, published.
        let published =
            serde_json::to_value(b.approval_key_put(USER, &[7; 32], None, now).unwrap()).unwrap();
        let record: Value =
            serde_json::from_str(published["request"]["body"].as_str().unwrap()).unwrap();
        let approval = e2e::unhex(record["record"]["sealed"].as_str().unwrap()).unwrap();
        b.store_keys(None, Some((&approval, 1)), now).unwrap();

        // The feed carries the intent: the fold takes it as the person's,
        // waiting for the holder's machine.
        let aid = store::RecordId::parse(target.rsplit('/').next().unwrap()).unwrap();
        let sealed_answer = e2e::unhex(body["record"]["sealed"].as_str().unwrap()).unwrap();
        let view = serde_json::to_value(
            b.store_feed(
                3,
                &page(
                    vec![rec(&aid, Kind::Answer, 1, &sealed_answer, &fresh_at)],
                    4,
                ),
                now,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(progress(&view).as_deref(), Some("queued"));
        let effective = &view["lists"][0]["decisions"][0]["effective"];
        assert_eq!(
            (
                effective["by"].as_str(),
                effective["mine"].as_bool(),
                effective["choice"]["option"].as_str()
            ),
            (Some("person"), Some(true), Some("a"))
        );
        reloaded(
            kept.load::<Native>().0,
            &b.store_cache().unwrap(),
            &host.to_string(),
            &hid,
            &sealed_head.bytes,
            now,
        );

        // The holder applies it: Accepted by its machine.
        let answer = view["lists"][0]["decisions"][0]["effective"]["answer"]
            .as_str()
            .unwrap()
            .to_string();
        let v2 = list(
            "applied",
            vec![Ruling {
                answer: answer.clone(),
                decision: "d-1".into(),
                verdict: Verdict::Applied,
                by: host.to_string(),
                at: AT.into(),
            }],
        );
        let sealed_v2 = store::seal(
            &store::Write {
                kind: Kind::List,
                id: lid,
                version: 2,
                previous: Some(&sealed_v1.bytes),
                body: &serde_json::to_vec(&v2).unwrap(),
            },
            &by,
        )
        .unwrap();
        let view = serde_json::to_value(
            b.store_feed(
                4,
                &page(
                    vec![rec(&lid, Kind::List, 2, &sealed_v2.bytes, &fresh_at)],
                    5,
                ),
                now,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(progress(&view).as_deref(), Some("accepted"));
        // Settled: no answer is sealed for it now.
        assert!(
            b.store_answer(
                USER,
                &lid.to_string(),
                "d-1",
                &Choice::Option("b".into()),
                Some(&[7; 32]),
                None,
                now
            )
            .is_err()
        );

        // A rollback to version 1 keeps version 2, and says so.
        let view = serde_json::to_value(
            b.store_feed(
                5,
                &page(
                    vec![rec(&lid, Kind::List, 1, &sealed_v1.bytes, &fresh_at)],
                    6,
                ),
                now,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(progress(&view).as_deref(), Some("accepted"));
        assert!(
            view["problems"][0]
                .as_str()
                .unwrap()
                .contains("conflicting version of this list"),
            "{view}"
        );
        // A page that is not the one after the cursor is refused.
        assert!(b.store_feed(2, &page(Vec::new(), 7), now).is_err());

        // The holder's machine offline ten minutes: Continue is offered.
        let view = serde_json::to_value(b.store_view(now + 11 * 60_000).unwrap()).unwrap();
        assert_eq!(
            (
                view["lists"][0]["holderOnline"].as_bool(),
                view["lists"][0]["continueOffered"].as_bool()
            ),
            (Some(false), Some(true))
        );
        let _ = me;
    }

    #[test]
    fn signs_the_feed_and_the_id_key_reads() {
        let me = "0123456789abcdef0123456789abcdef";
        use gruntas_wasm::device::allowed;
        assert!(allowed(
            "GET",
            &format!("/v1/users/{USER}/state/feed?since=0&wait=25"),
            me
        ));
        assert!(allowed(
            "GET",
            &format!("/v1/users/{USER}/records/id_key"),
            me
        ));
        for bad in [
            "/state/feed?since=0&wait=26",
            "/state/feed?since=x&wait=1",
            "/state/feed",
            "/state/feed?wait=1&since=0",
            "/state/records/ab",
        ] {
            assert!(
                !allowed("GET", &format!("/v1/users/{USER}{bad}"), me),
                "{bad}"
            );
        }
    }
}
