//! The browser device's WebAssembly module (BRD-2, D1, D4): gruntas-core's
//! crypto with exactly the operations a browser does, and nothing else. The
//! key origin's worker is its one caller; the dashboard never loads it.
//!
//! `BrowserDevice` is the whole surface. Its methods, and `free`, are all the
//! module exports (`tests/exports.rs` fails when another appears): pair as
//! device B (`pairStart`, `pairReceiveSpake`, `pairReceiveReply`,
//! `pairAcknowledge`, `pairCancel`), publish the restore blob a pairing
//! sealed, seal it again at an add, and restore from one (`signRestoreBlob`,
//! `signRestoreReseal`, `restoreOpen`,
//! `restoreFinish`, the onboarding-link spec D11), keep keys through a provided storage (`loadSlot`,
//! `takeWrites`, `state`), adopt the device list and a rotated key
//! generation (`adoptDeviceList`, `adoptKeyGeneration`), open what machines
//! sealed (`openPresence`, `openBoard`, `openAnswer`, `openAnswerRecord`),
//! sign a registry request (`signRequest`), seal and sign a host command
//! (`sealHostCommand`), approve a step-up act with the approval key and
//! publish that key (`approve`, `publishApprovalKey`, Telegram spec D10;
//! the desktop's into the person's `approvalKeys` record, `approvalKeyPut`),
//! approve a machine's add and seal it to a machine as the `addMachine`
//! command (`approveAddMachine`, `sealAddMachine`, the onboarding-link
//! spec D7),
//! write the assistant record (`recordWrite`, D14), open it and the
//! notebook for the Mini App's Gruntas tab (`openAssistant`, D9), sign the
//! ring preferences (`signPreferences`, D8), hash a permission prompt's
//! input for an Allow (`permissionInputHash`, D12), read the central store
//! from the cache the key origin keeps and its feed (`storeOpen`,
//! `storeKeys`, `storeFeed`, `storeView`, `storeCache`, central state
//! D20) and answer a decision there as a signed intent the approval key
//! signs (`storeAnswer`, `storeUnsent`, D12, D15), read the machine names
//! record and write a change to it (`namesOpen`, `namesWrite`,
//! `namesRetry`, the machine names spec R-NAME-10), and `lock`. No
//! call returns a key, and none takes
//! bytes it will sign: every rule is in `device`, which `cargo test` runs
//! natively too.
//!
//! What the module cannot do is make a person confirm. `sealHostCommand`
//! signs a steer or a decision answer on any call; the confirmation popup
//! (ts/protocol.ts) is the key origin's worker's gate, in front of it.
//!
//! The TypeScript for it is `ts/types.d.ts`, spliced into the generated
//! declarations, and `ts/gruntas_wasm.d.ts` is the generated file, kept in
//! the repository so the worker and frame are written against it before the
//! module is built (`make wasm-typings` regenerates it; CI checks it).

use wasm_bindgen::prelude::*;

pub mod device;
pub mod names;
pub mod store;

use device::{Browser, CommandRequest, KeyWraps, ListEntry};

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &'static str = include_str!("../ts/types.d.ts");

fn js(e: String) -> JsError {
    JsError::new(&e)
}

/// A typed value as a plain JavaScript object: maps as objects, so a JSON
/// value reads as it was written; a missing value as `null`; bytes as a
/// `Uint8Array` (not `json_compatible`'s array of numbers).
fn out<T: serde::Serialize>(v: &T) -> Result<JsValue, JsError> {
    v.serialize(
        &serde_wasm_bindgen::Serializer::new()
            .serialize_maps_as_objects(true)
            .serialize_missing_as_null(true),
    )
    .map_err(|e| JsError::new(&e.to_string()))
}

fn from<T: serde::de::DeserializeOwned>(v: JsValue) -> Result<T, JsError> {
    serde_wasm_bindgen::from_value(v).map_err(|e| JsError::new(&e.to_string()))
}

/// One browser's device: its keys in memory, and what it may do with them.
#[wasm_bindgen]
pub struct BrowserDevice(Browser);

#[wasm_bindgen]
impl BrowserDevice {
    /// A device signing for the registry at `apiOrigin`, which the key
    /// origin fixes itself.
    #[wasm_bindgen(constructor)]
    pub fn new(
        #[wasm_bindgen(js_name = apiOrigin)] api_origin: &str,
    ) -> Result<BrowserDevice, JsError> {
        Browser::new(api_origin).map(BrowserDevice).map_err(js)
    }

    /// Puts a slot's bytes, as `takeWrites` gave them, back in memory.
    #[wasm_bindgen(js_name = loadSlot)]
    pub fn load_slot(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "SlotName")] slot: &str,
        bytes: &[u8],
    ) -> Result<(), JsError> {
        self.0.load_slot(slot, bytes).map_err(js)
    }

    /// The slot writes the keys made since the last call, to keep sealed.
    #[wasm_bindgen(js_name = takeWrites, unchecked_return_type = "SlotWrite[]")]
    pub fn take_writes(&mut self) -> Result<JsValue, JsError> {
        out(&self.0.take_writes())
    }

    /// What is held: public values only.
    #[wasm_bindgen(unchecked_return_type = "State")]
    pub fn state(&mut self) -> Result<JsValue, JsError> {
        out(&self.0.state().map_err(js)?)
    }

    /// Pairing as device B, a browser: the hello for A. With `approvalSeed`
    /// (wiped here), the approval key's fingerprint rides in the pairing
    /// for the machine to pin (onboarding spec D9).
    #[wasm_bindgen(js_name = pairStart)]
    pub fn pair_start(
        &mut self,
        name: &str,
        os: &str,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(js_name = aDevice)] a_device: &str,
        code: &str,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, JsError> {
        let seed = approval_seed.map(gruntas_core::Zeroizing::new);
        self.0
            .pair_start(
                name,
                os,
                user_id,
                a_device,
                code,
                seed.as_deref().map(|s| s.as_slice()),
            )
            .map_err(js)
    }

    /// A's SPAKE2 message in, B's confirmation out.
    #[wasm_bindgen(js_name = pairReceiveSpake)]
    pub fn pair_receive_spake(&mut self, message: &[u8]) -> Result<Vec<u8>, JsError> {
        self.0.pair_receive_spake(message).map_err(js)
    }

    /// A's sealed reply in, checked and kept in memory. Take the writes and
    /// keep them, then ask for the acknowledgement.
    #[wasm_bindgen(js_name = pairReceiveReply, unchecked_return_type = "Paired")]
    pub fn pair_receive_reply(&mut self, reply: &[u8]) -> Result<JsValue, JsError> {
        out(&self.0.pair_receive_reply(reply).map_err(js)?)
    }

    /// B's acknowledgement for A, once, and only after the writes were taken.
    #[wasm_bindgen(js_name = pairAcknowledge)]
    pub fn pair_acknowledge(&mut self) -> Result<Vec<u8>, JsError> {
        self.0.pair_acknowledge().map_err(js)
    }

    /// Ends a pairing: its code is used up.
    #[wasm_bindgen(js_name = pairCancel)]
    pub fn pair_cancel(&mut self) {
        self.0.pair_cancel();
    }

    /// The PUT that keeps this browser's restore blob under its passkey's
    /// credential id (D11), signed, with the module's own body; null when
    /// the pairing sealed none.
    #[wasm_bindgen(js_name = signRestoreBlob, unchecked_return_type = "SignedRequest | null")]
    pub fn sign_restore_blob(
        &mut self,
        #[wasm_bindgen(js_name = credentialId)] credential_id: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .sign_restore_blob(credential_id, millis(now_ms)?)
            .map_err(js)?)
    }

    /// The restore blob sealed again over what this browser holds now,
    /// under the key from an add ceremony's approval seed (wiped by the
    /// call), as the PUT that keeps it under the passkey's credential id.
    #[wasm_bindgen(js_name = signRestoreReseal, unchecked_return_type = "SignedRequest")]
    pub fn sign_restore_reseal(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        account: Option<String>,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        #[wasm_bindgen(js_name = credentialId)] credential_id: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let put = millis(now_ms).and_then(|now| {
            self.0
                .sign_restore_reseal(
                    user_id,
                    account.as_deref(),
                    approval_seed,
                    credential_id,
                    now,
                )
                .map_err(js)
        });
        approval_seed.fill(0);
        out(&put?)
    }

    /// A restore blob opened with the approval seed of the passkey prompt
    /// that found it (wiped by the call): who it says this browser is.
    /// Nothing is kept until `restoreFinish`.
    #[wasm_bindgen(js_name = restoreOpen, unchecked_return_type = "Restored")]
    pub fn restore_open(
        &mut self,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        sealed: &[u8],
    ) -> Result<JsValue, JsError> {
        let opened = self.0.restore_open(approval_seed, sealed).map_err(js);
        approval_seed.fill(0);
        out(&opened?)
    }

    /// The registry's device list, held to the opened blob's head and
    /// listing this browser, and the user key brought up to it with this
    /// browser's wrap (`wraps`, from its own `…/key`; null when the list
    /// names the generation the blob holds); only then the keys kept.
    #[wasm_bindgen(js_name = restoreFinish, unchecked_return_type = "State")]
    pub fn restore_finish(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "ListEntry[]")] entries: JsValue,
        #[wasm_bindgen(unchecked_param_type = "KeyWraps | null")] wraps: JsValue,
    ) -> Result<JsValue, JsError> {
        let entries: Vec<ListEntry> = from(entries)?;
        let wraps: Option<KeyWraps> = from(wraps)?;
        out(&self
            .0
            .restore_finish(&entries, wraps.as_ref())
            .map_err(js)?)
    }

    /// The registry's device list, verified and kept.
    #[wasm_bindgen(js_name = adoptDeviceList, unchecked_return_type = "State")]
    pub fn adopt_device_list(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "ListEntry[]")] entries: JsValue,
    ) -> Result<JsValue, JsError> {
        let entries: Vec<ListEntry> = from(entries)?;
        out(&self.0.adopt_device_list(&entries).map_err(js)?)
    }

    /// A rotated user key generation, verified and kept.
    #[wasm_bindgen(js_name = adoptKeyGeneration, unchecked_return_type = "State")]
    pub fn adopt_key_generation(
        &mut self,
        #[wasm_bindgen(unchecked_param_type = "KeyWraps")] wraps: JsValue,
    ) -> Result<JsValue, JsError> {
        let wraps: KeyWraps = from(wraps)?;
        out(&self.0.adopt_key_generation(&wraps).map_err(js)?)
    }

    /// A host's presence, opened.
    #[wasm_bindgen(js_name = openPresence, unchecked_return_type = "Announcement")]
    pub fn open_presence(&mut self, host: &str, sealed: &[u8]) -> Result<JsValue, JsError> {
        out(&self.0.open_presence(host, sealed).map_err(js)?)
    }

    /// A host's status board, opened.
    #[wasm_bindgen(js_name = openBoard, unchecked_return_type = "Board")]
    pub fn open_board(&mut self, host: &str, sealed: &[u8]) -> Result<JsValue, JsError> {
        out(&self.0.open_board(host, sealed).map_err(js)?)
    }

    /// A host's answer to one of this browser's commands, opened.
    #[wasm_bindgen(js_name = openAnswer, unchecked_return_type = "HostAnswer")]
    pub fn open_answer(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<JsValue, JsError> {
        out(&self.0.open_answer(command, host, sealed).map_err(js)?)
    }

    /// A command's answer record, opened.
    #[wasm_bindgen(js_name = openAnswerRecord, unchecked_return_type = "HostAnswer")]
    pub fn open_answer_record(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .open_answer_record(command, host, sealed)
            .map_err(js)?)
    }

    /// Signs a GET of the device list, this browser's own wrapped key, a
    /// command's answer or answer record, or an add link's request, or the
    /// POST that claims that request; refuses any other request.
    #[wasm_bindgen(js_name = signRequest, unchecked_return_type = "SignedRequest")]
    pub fn sign_request(
        &mut self,
        method: &str,
        target: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .sign_request(method, target, millis(now_ms)?)
            .map_err(js)?)
    }

    /// Builds, seals and signs a host command from typed fields, with the
    /// person as its origin.
    #[wasm_bindgen(js_name = sealHostCommand, unchecked_return_type = "CommandPost")]
    pub fn seal_host_command(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        to: &str,
        #[wasm_bindgen(unchecked_param_type = "CommandRequest")] command: JsValue,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let command: CommandRequest = from(command)?;
        out(&self
            .0
            .seal_host_command(user_id, to, &command, millis(now_ms)?)
            .map_err(js)?)
    }

    /// A step-up act approved under `epoch` with the approval key its own
    /// unlock derived (`approvalSeed`, 32 bytes, wiped by the call, in the
    /// module and in the caller's array alike): the key and its signature,
    /// over the act's typed fields.
    #[wasm_bindgen(unchecked_return_type = "Approval")]
    pub fn approve(
        &mut self,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        #[wasm_bindgen(unchecked_param_type = "Act")] act: JsValue,
        epoch: f64,
    ) -> Result<JsValue, JsError> {
        let approved = (|| {
            let act: gruntas_core::approval::Act = from(act)?;
            if epoch.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&epoch) {
                return Err(JsError::new("the epoch is not a whole number"));
            }
            self.0
                .approve(approval_seed, &act, epoch as u64)
                .map_err(js)
        })();
        approval_seed.fill(0);
        out(&approved?)
    }

    /// The `AddMachine` act (the onboarding-link spec, D7 step 3) approved
    /// with the approval key its own unlock derived (`approvalSeed`, wiped
    /// by the call as `approve` wipes it): refused unless it lapses after
    /// `nowMs` and at most 10 minutes past it.
    #[wasm_bindgen(js_name = approveAddMachine, unchecked_return_type = "Approval")]
    pub fn approve_add_machine(
        &mut self,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        #[wasm_bindgen(unchecked_param_type = "AddMachine")] act: JsValue,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let approved = (|| {
            let act: gruntas_core::add_machine::AddMachine = from(act)?;
            self.0
                .approve_add_machine(approval_seed, &act, millis(now_ms)?)
                .map_err(js)
        })();
        approval_seed.fill(0);
        out(&approved?)
    }

    /// The add's order, the act, its approval and the new machine's code,
    /// sealed to the machine `to` as the `addMachine` host command and
    /// signed as the POST that carries it (D7 step 4): to a machine on the
    /// verified list only.
    #[wasm_bindgen(js_name = sealAddMachine, unchecked_return_type = "CommandPost")]
    pub fn seal_add_machine(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        to: &str,
        #[wasm_bindgen(unchecked_param_type = "AddMachine")] act: JsValue,
        #[wasm_bindgen(unchecked_param_type = "Approval")] approval: JsValue,
        code: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let act: gruntas_core::add_machine::AddMachine = from(act)?;
        let approval: gruntas_core::approval::Approval = from(approval)?;
        out(&self
            .0
            .seal_add_machine(user_id, to, &act, &approval, code, millis(now_ms)?)
            .map_err(js)?)
    }

    /// The approval key from `approvalSeed`, published: its public half
    /// signed by this browser's device key for `userId`, and its fingerprint.
    /// The seed is wiped by the call, as `approve` wipes it.
    #[wasm_bindgen(js_name = publishApprovalKey, unchecked_return_type = "ApprovalPublication")]
    pub fn publish_approval_key(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
    ) -> Result<JsValue, JsError> {
        let published = self
            .0
            .publish_approval_key(user_id, approval_seed)
            .map_err(js);
        approval_seed.fill(0);
        out(&published?)
    }

    /// The desktop's approval key from `approvalSeed` (its own passkey
    /// ceremony under the approval salt, Telegram spec D10) put into the
    /// person's `approvalKeys` record: `record` as the registry holds it at
    /// `recordRevision` (none: it holds none), sealed one revision up and
    /// signed as the PUT that replaces exactly that one; and the key's
    /// fingerprint. The seed is wiped by the call.
    #[wasm_bindgen(js_name = approvalKeyPut, unchecked_return_type = "ApprovalRecordPut")]
    pub fn approval_key_put(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        record: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = recordRevision)] record_revision: f64,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let put = whole(record_revision)
            .and_then(|r| millis(now_ms).map(|now| (r, now)))
            .and_then(|(r, now)| {
                self.0
                    .approval_key_put(
                        user_id,
                        approval_seed,
                        record.as_deref().map(|b| (b, r)),
                        now,
                    )
                    .map_err(js)
            });
        approval_seed.fill(0);
        out(&put?)
    }

    /// The assistant record changed as `write` says (Telegram spec D11,
    /// D14): `sealed` as the registry holds it at `revision` (none: it holds
    /// no record in this release's format, which is refused), sealed one
    /// revision up and signed as the PUT that replaces exactly that one. A
    /// step-up write (a plan approved, a rule accepted or deleted, the lease
    /// renewed, resume) takes `approvalSeed`, wiped by the call as `approve`
    /// wipes it; the rest take an empty one.
    #[wasm_bindgen(js_name = recordWrite, unchecked_return_type = "RecordPut")]
    pub fn record_write(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        sealed: Option<Vec<u8>>,
        revision: f64,
        #[wasm_bindgen(unchecked_param_type = "RecordWrite")] write: JsValue,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let put = (|| {
            let write: device::BrowserWrite = from(write)?;
            if revision.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&revision) {
                return Err(JsError::new("the revision is not a whole number"));
            }
            let seed = (!approval_seed.is_empty()).then_some(&approval_seed[..]);
            self.0
                .record_write(
                    user_id,
                    sealed.as_deref(),
                    revision as u64,
                    &write,
                    seed,
                    millis(now_ms)?,
                )
                .map_err(js)
        })();
        approval_seed.fill(0);
        out(&put?)
    }

    /// The assistant as the Mini App's Gruntas tab shows it (Telegram spec
    /// D9): the attributed record and the notebook as the registry holds
    /// them, each at its revision (none: it holds none), opened and their
    /// writers checked; the notebook's plans with their steps' hashes, and
    /// its recommendations for open decisions (the inbox's Needs you).
    #[wasm_bindgen(js_name = openAssistant, unchecked_return_type = "AssistantView")]
    pub fn open_assistant(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        record: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = recordRevision)] record_revision: f64,
        notebook: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = notebookRevision)] notebook_revision: f64,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let (r, n) = (whole(record_revision)?, whole(notebook_revision)?);
        out(&self
            .0
            .open_assistant(
                user_id,
                record.as_deref().map(|b| (b, r)),
                notebook.as_deref().map(|b| (b, n)),
                millis(now_ms)?,
            )
            .map_err(js)?)
    }

    /// The person's ring preferences (Telegram spec D8), checked and signed
    /// as the PUT that writes them to the registry.
    #[wasm_bindgen(js_name = signPreferences, unchecked_return_type = "SignedRequest")]
    pub fn sign_preferences(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(unchecked_param_type = "RingPreferences")] preferences: JsValue,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let preferences: gruntas_core::ring::Preferences = from(preferences)?;
        out(&self
            .0
            .sign_preferences(user_id, &preferences, millis(now_ms)?)
            .map_err(js)?)
    }

    /// This Telegram account bound to the person (Telegram spec D15):
    /// Telegram's launch data, signed as the PUT that binds it.
    #[wasm_bindgen(js_name = signTelegramBinding, unchecked_return_type = "SignedRequest")]
    pub fn sign_telegram_binding(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(js_name = initData)] init_data: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .sign_telegram_binding(user_id, init_data, millis(now_ms)?)
            .map_err(js)?)
    }

    /// A permission prompt's input hash (Telegram spec D12): SHA-256 over
    /// `session`, `tool` and `input`'s RFC 8785 canonical form, lowercase
    /// hex, as the machine computes it. What an Allow approves (`approve`
    /// with `{ type: "permission", inputHash }`): computed here from the
    /// prompt shown, never taken from the machine.
    #[wasm_bindgen(js_name = permissionInputHash)]
    pub fn permission_input_hash(
        &self,
        session: &str,
        tool: &str,
        input: JsValue,
    ) -> Result<String, JsError> {
        let input: serde_json::Value = from(input)?;
        gruntas_core::permission::input_hash(session, tool, &input).map_err(js)
    }

    /// The central store for `userId` from the cache the key origin kept
    /// (none: a first read), and what it shows: the inbox draws it before
    /// the network answers (central state D20).
    #[wasm_bindgen(js_name = storeOpen, unchecked_return_type = "StoreView")]
    pub fn store_open(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        cache: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .store_open(user_id, cache.as_deref(), millis(now_ms)?)
            .map_err(js)?)
    }

    /// The store's id key record and the approval keys record as the
    /// registry holds them, each at its revision (none: not read), opened
    /// and kept; and the view.
    #[wasm_bindgen(js_name = storeKeys, unchecked_return_type = "StoreView")]
    pub fn store_keys(
        &mut self,
        #[wasm_bindgen(js_name = idKey)] id_key: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = idKeyRevision)] id_key_revision: f64,
        #[wasm_bindgen(js_name = approvalKeys)] approval_keys: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = approvalRevision)] approval_revision: f64,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let (i, a) = (whole(id_key_revision)?, whole(approval_revision)?);
        out(&self
            .0
            .store_keys(
                id_key.as_deref().map(|b| (b, i)),
                approval_keys.as_deref().map(|b| (b, a)),
                millis(now_ms)?,
            )
            .map_err(js)?)
    }

    /// A page of the store's feed as the registry answered it, asked
    /// `since` (the view's cursor; 0 starts again), applied; and the view.
    #[wasm_bindgen(js_name = storeFeed, unchecked_return_type = "StoreView")]
    pub fn store_feed(
        &mut self,
        since: f64,
        body: &[u8],
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self
            .0
            .store_feed(whole(since)?, body, millis(now_ms)?)
            .map_err(js)?)
    }

    /// The store as it shows now: a holder's machine goes offline with
    /// time alone.
    #[wasm_bindgen(js_name = storeView, unchecked_return_type = "StoreView")]
    pub fn store_view(
        &mut self,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self.0.store_view(millis(now_ms)?).map_err(js)?)
    }

    /// The store's cache, for the key origin to keep as it is.
    #[wasm_bindgen(js_name = storeCache)]
    pub fn store_cache(&self) -> Result<Vec<u8>, JsError> {
        self.0.store_cache().map_err(js)
    }

    /// The person's answer to a decision the store holds, as a signed
    /// intent approved by the key from `approvalSeed` (a passkey or Face
    /// ID ceremony's, wiped by the call; empty: refused, central state
    /// D12, D15), signed as the PUT that writes it.
    #[wasm_bindgen(js_name = storeAnswer, unchecked_return_type = "AnswerPut")]
    #[allow(clippy::too_many_arguments)]
    pub fn store_answer(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        list: &str,
        decision: &str,
        #[wasm_bindgen(unchecked_param_type = "{ option: string } | { text: string }")]
        choice: JsValue,
        #[wasm_bindgen(js_name = approvalSeed)] approval_seed: &mut [u8],
        via: Option<String>,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let put = (|| {
            let choice: gruntas_core::lists::Choice = from(choice)?;
            let seed = (!approval_seed.is_empty()).then_some(&approval_seed[..]);
            self.0
                .store_answer(user_id, list, decision, &choice, seed, via, millis(now_ms)?)
                .map_err(js)
        })();
        approval_seed.fill(0);
        out(&put?)
    }

    /// The answer `answer`, which the registry did not take, no longer
    /// shown Sent: the person can answer again.
    #[wasm_bindgen(js_name = storeUnsent)]
    pub fn store_unsent(&mut self, answer: &str) -> Result<(), JsError> {
        self.0.store_unsent(answer).map_err(js)
    }

    /// The machine names record for `userId` (the machine names spec,
    /// R-NAME-1, R-NAME-10): `kept`, the last good one the key origin kept,
    /// and `record`, the registry's now (none: it holds none), each sealed
    /// at its revision, the second held to the first's pin; each machine on
    /// the device list as it shows, with its Tailscale default where
    /// `tailscale` gives its MagicDNS name, by device id. Keep `record` as
    /// the last good one only when the view's `refused` is null.
    #[wasm_bindgen(js_name = namesOpen, unchecked_return_type = "NamesView")]
    #[allow(clippy::too_many_arguments)]
    pub fn names_open(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        kept: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = keptRevision)] kept_revision: f64,
        record: Option<Vec<u8>>,
        #[wasm_bindgen(js_name = recordRevision)] record_revision: f64,
        #[wasm_bindgen(unchecked_param_type = "Record<string, string> | undefined")]
        tailscale: JsValue,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let (k, r) = (whole(kept_revision)?, whole(record_revision)?);
        let tailscale: std::collections::BTreeMap<String, String> = if tailscale.is_undefined() {
            Default::default()
        } else {
            from(tailscale)?
        };
        out(&self
            .0
            .names_open(
                user_id,
                kept.as_deref().map(|b| (b, k)),
                record.as_deref().map(|b| (b, r)),
                &tailscale,
                millis(now_ms)?,
            )
            .map_err(js)?)
    }

    /// A rename, clear, undo or alias change to the machine `device`, made
    /// by this browser (D10: never asked; D11: recorded as a browser's), on
    /// the record `namesOpen` opened last: signed as the PUT that replaces
    /// exactly that revision, or refused with the CLI's code and words.
    #[wasm_bindgen(js_name = namesWrite, unchecked_return_type = "NamesOutcome")]
    pub fn names_write(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        device: &str,
        #[wasm_bindgen(unchecked_param_type = "NamesChange")] change: JsValue,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        let change: gruntas_core::machine_names::Change = from(change)?;
        out(&self
            .0
            .names_write(user_id, device, change, millis(now_ms)?)
            .map_err(js)?)
    }

    /// The registry refused the last `namesWrite` as a conflict: the same
    /// change made again, once, on the record `namesOpen` read since
    /// (R-NAME-3); a second conflict is refused as `conflict`.
    #[wasm_bindgen(js_name = namesRetry, unchecked_return_type = "NamesOutcome")]
    pub fn names_retry(
        &mut self,
        #[wasm_bindgen(js_name = userId)] user_id: &str,
        #[wasm_bindgen(js_name = nowMs)] now_ms: f64,
    ) -> Result<JsValue, JsError> {
        out(&self.0.names_retry(user_id, millis(now_ms)?).map_err(js)?)
    }

    /// Wipes every key held. The keys are back only as the caller loads them.
    pub fn lock(&mut self) {
        self.0.lock();
    }
}

/// A Unix time in milliseconds from a JavaScript number: a whole, safe one.
fn millis(n: f64) -> Result<i64, JsError> {
    if n.fract() != 0.0 || !(1.0..=9_007_199_254_740_991.0).contains(&n) {
        return Err(JsError::new("the time is not a Unix time in milliseconds"));
    }
    Ok(n as i64)
}

/// A revision from a JavaScript number: a whole, safe one.
fn whole(n: f64) -> Result<u64, JsError> {
    if n.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&n) {
        return Err(JsError::new("the revision is not a whole number"));
    }
    Ok(n as u64)
}
