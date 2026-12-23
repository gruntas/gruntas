//! The browser device's operations, in plain Rust (BRD-2). `lib.rs` is only
//! the bridge: every rule is here, so it runs under `cargo test` as it runs
//! in the browser, and the module can do no more than this file does.
//!
//! What the module is, and is not:
//!
//! - **Keys** live in a `Keystore` over an in-memory `Slots`, which
//!   JavaScript fills with `load_slot` and empties with `take_writes`. The
//!   bytes are the keystore's own slot formats, which the key origin keeps
//!   sealed under the passkey; nothing here reads or writes a key any other
//!   way, and no operation returns one. A slot's bytes come back only as the
//!   write the keystore made, for the caller to seal and keep.
//! - **Nothing is composed by the caller.** A host command is built from
//!   typed fields, with the person as its origin, sealed, and wrapped in the
//!   registry's body here; a registry request is signed only for the four
//!   routes the key origin may ask (`allowed`), over a signing input this
//!   file builds, with the registry origin fixed when the module is made.
//! - **No device list entry is ever made or signed.** The list is only
//!   verified and kept (`Keystore::save_device_list`), and a browser's own
//!   entry is made by the machine that adds it.
//! - **No clock, no network.** The time is the caller's (`now_ms`), and the
//!   module makes no request: ciphertext comes in, signed requests and
//!   plaintext go out.

use gruntas_core::Zeroizing;
use gruntas_core::add_machine::{self, AddMachine, Order};
use gruntas_core::assistant::attributed;
pub use gruntas_core::assistant::attributed::BrowserWrite;
use gruntas_core::assistant::{RecordKind, StoredRecommendation};
use gruntas_core::device_chain::{Chain, Kind, SignedEntry};
use gruntas_core::e2e::{self, DeviceId, DeviceKey, DeviceSigner};
use gruntas_core::host_command::{
    self, DecideRequest, HostAnswer, HostCommand, ListsQuery, MAX_SESSION_ID, MAX_STEER_TEXT,
    session_id_shaped,
};
use gruntas_core::keystore::{KeyStorage, Keystore, MemoryStorage, Slot, StorageLock};
use gruntas_core::lists::{self, Choice};
use gruntas_core::pairing::{AwaitReply, Binding, NewDevice, PairB, PairingCode, PeerKind};
use gruntas_core::pairing_payload;
use gruntas_core::presence::{self, Announcement};
use gruntas_core::protocol::{Origin, OriginKind};
use gruntas_core::restore_blob;
use gruntas_core::status::{self, Board};
use gruntas_core::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// The registry's signing input starts with this line (gruntas-api's
/// `REGISTRY_V2_LABEL`), which keeps a registry signature apart from a
/// relay join's.
pub const REGISTRY_LABEL: &str = "krowk/registry/v2";

/// The API's path prefix, as the dashboard sends it: the signing input names
/// the target "exactly as sent".
const API_PREFIX: &str = "/v1";

/// The slots a browser holds, by the names JavaScript uses. A browser holds
/// no account key: it was never given one.
const SLOTS: [(&str, Slot); 4] = [
    ("device", Slot::Device),
    ("signing", Slot::Signing),
    ("user-keys", Slot::UserKeys),
    ("device-list", Slot::DeviceList),
];

fn slot_named(name: &str) -> Result<Slot, String> {
    SLOTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
        .ok_or_else(|| format!("{name:?} is not a slot a browser device keeps"))
}

fn name_of(slot: Slot) -> &'static str {
    SLOTS
        .iter()
        .find(|(_, s)| *s == slot)
        .map_or("account", |(n, _)| n)
}

/// One slot's bytes as the keystore wrote them, or its removal. The bytes
/// hold the device and signing secrets in the keystore's own format: the one
/// seam through which key material leaves the module, for the caller to seal
/// at once. They are wiped here when this is dropped; the copies JavaScript
/// makes are the caller's to keep short (and a sealed blob needs a counter the
/// caller binds, or an older one can be put back: the module cannot tell).
pub struct SlotWrite {
    pub slot: &'static str,
    /// None: the slot was emptied.
    pub bytes: Option<Zeroizing<Vec<u8>>>,
}

impl Serialize for SlotWrite {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut o = s.serialize_struct("SlotWrite", 2)?;
        o.serialize_field("slot", self.slot)?;
        o.serialize_field(
            "bytes",
            &self.bytes.as_ref().map(|b| serde_bytes::Bytes::new(b)),
        )?;
        o.end()
    }
}

type Log = Vec<(Slot, Option<Zeroizing<Vec<u8>>>)>;

/// The keystore's storage: memory, wiped when replaced or dropped, that
/// logs every write the keystore makes so the caller can keep it.
#[derive(Default)]
struct Slots {
    inner: MemoryStorage,
    writes: Mutex<Log>,
}

impl Slots {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.writes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl KeyStorage for Slots {
    fn read(&self, slot: Slot) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        self.inner.read(slot)
    }
    fn write(&self, slot: Slot, bytes: &[u8]) -> Result<(), String> {
        self.inner.write(slot, bytes)?;
        self.log()
            .push((slot, Some(Zeroizing::new(bytes.to_vec()))));
        Ok(())
    }
    fn remove(&self, slot: Slot) -> Result<(), String> {
        self.inner.remove(slot)?;
        self.log().push((slot, None));
        Ok(())
    }
    fn lock(&self, slot: Slot) -> Result<StorageLock, String> {
        self.inner.lock(slot)
    }
    fn describe(&self, slot: Slot) -> String {
        format!("this browser's {} slot", name_of(slot))
    }
}

/// What this browser holds, for the key frame to say. Public values only.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// None until a pairing has made the device key.
    pub device: Option<Identity>,
    /// Whether the user keys and the device list are held and agree.
    pub paired: bool,
    /// The user key generation held, and the one the kept device list names:
    /// a rotation leaves the first behind until `adopt_key_generation`.
    pub held_generation: Option<u32>,
    pub list_generation: Option<u32>,
    pub list_seq: Option<u64>,
    pub devices: Vec<DeviceSummary>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub id: String,
    pub device_public: String,
    pub signing_public: String,
}

/// A device on the verified list, as a confirmation names it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub os: String,
    pub kind: &'static str,
    /// This browser.
    pub own: bool,
}

/// The signed pieces of a registry request, for the dashboard to send as
/// they are: the module never sends one.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedRequest {
    pub method: &'static str,
    /// Path and query as sent, with the API's `/v1`.
    pub target: String,
    /// The body as sent; None for a GET.
    pub body: Option<String>,
    pub headers: BTreeMap<&'static str, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandPost {
    /// The command's id, which the dashboard polls its answer by.
    pub command_id: String,
    pub to: String,
    pub request: SignedRequest,
}

/// A write of the assistant record (`record_write`): the revision it
/// writes, the one it replaces, and the signed PUT that carries it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordPut {
    pub revision: u64,
    pub replaces: u64,
    pub request: SignedRequest,
}

/// What the dashboard asks of a host, as typed fields. Nothing else reaches
/// a command: the origin is this module's, and a `message` or `interrupt` is
/// sent as the person's.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CommandRequest {
    Ping {
        session: Option<String>,
    },
    Lists {
        project: Option<String>,
        key: Option<String>,
        page: Option<String>,
    },
    /// `approval`: a permission prompt's Allow, approved with `approve`
    /// over its `permissionInputHash` (the Telegram spec, D12).
    Decide {
        decision: String,
        choice: Choice,
        #[serde(default)]
        approval: Option<gruntas_core::approval::Approval>,
        #[serde(default)]
        via: Option<String>,
    },
    Message {
        session: String,
        text: String,
        #[serde(default)]
        via: Option<String>,
    },
    Interrupt {
        session: String,
        #[serde(default)]
        via: Option<String>,
    },
    /// A page of a session's redacted transcript (the Telegram spec, D9):
    /// a machine takes it from a browser at `remote` full.
    Read {
        session: String,
        page: Option<String>,
    },
    /// What a ring's nonce names, on the machine that rang (D7): a hint,
    /// never authority.
    Ring {
        nonce: String,
    },
    /// The person's words to the assistant (the Telegram spec, D9), sent
    /// to the designated machine as the person's own: answered `reply`.
    AssistantRequest {
        text: String,
    },
    /// A page of the assistant's ledger, on the designated machine.
    Ledger {
        page: Option<String>,
    },
    /// A setting of the target narrowed (D10, D11): every level takes it.
    Lower {
        setting: gruntas_core::remote::Lowered,
        value: String,
    },
    /// The holder session of a list the store shows, its machine asleep,
    /// continued on the target from its synced log and pushed commits, in
    /// the target's clone of the list's project (central state D18): a
    /// `take` with `fromLog`. Only for a list this browser opened.
    Continue {
        session: String,
        project: String,
        #[serde(default)]
        via: Option<String>,
    },
}

/// The ring preferences' route under the person (D8, the registry train's
/// RT04; the development registry stands in).
pub const PREFERENCES: &str = "ring_preferences";
/// The person's Telegram binding (D15), PUT by `sign_telegram_binding` alone.
pub const TELEGRAM_BINDING: &str = "telegram_binding";
/// The longest launch data taken: Telegram's runs to a few hundred bytes.
const TELEGRAM_LAUNCH_MAX: usize = 4096;

/// The assistant as the Gruntas tab shows it (`Browser::open_assistant`).
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantView {
    /// The record's revision, which a write replaces; 0 for none.
    pub revision: u64,
    pub epoch: u64,
    /// Whether a designation is in force.
    pub on: bool,
    /// The designated machine's device id, and the machines it reaches.
    pub designated: Option<String>,
    pub reach: Vec<String>,
    /// When the lease started, and when it lapses, RFC 3339.
    pub since: Option<String>,
    pub lapses: Option<String>,
    /// In the lease's last 3 days, or past it: the renewal is asked.
    pub renewal_due: bool,
    pub focus: Option<String>,
    /// The record's own brief and wrap times; none for the brief: the
    /// designation's, as the machine set it.
    pub brief_at: Option<String>,
    pub wrap_at: Option<String>,
    /// A cap pause not yet lifted.
    pub paused: Option<gruntas_core::assistant::Pause>,
    pub rules: Vec<gruntas_core::assistant::Rule>,
    /// The rule proposals no rule took yet.
    pub proposals: Vec<gruntas_core::assistant::RuleProposal>,
    /// The proposed plans not yet lapsed, with their steps' hashes.
    pub plans: Vec<ShownPlan>,
    /// The plans approved under the current epoch, by id.
    pub approved: Vec<String>,
    /// The latest brief or wrap.
    pub brief: Option<gruntas_core::assistant::Brief>,
    /// Gruntas's recommendations for open decisions (Needs you).
    pub recommendations: Vec<StoredRecommendation>,
    /// Why the notebook did not open, when it did not: the plans, the
    /// proposals, the pause and the brief are then not shown.
    pub notebook_refused: Option<String>,
}

/// A proposed plan, as its review shows it: the stored steps, exactly, and
/// their hashes, which an approval signs.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownPlan {
    pub id: String,
    pub proposed_at: String,
    pub steps: Vec<gruntas_core::assistant::Step>,
    pub hashes: Vec<String>,
}

/// One entry of the registry's device list, as it serves it.
#[derive(Deserialize)]
pub struct ListEntry {
    pub entry: String,
    pub signatures: String,
}

/// The registry's wraps of the newest user key generation, as the
/// dashboard reads them: this browser's wrap of `generation`, and every
/// generation's wrap of the one before it (`wrapped_previous`, hex).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyWraps {
    pub generation: u32,
    pub wrapped_key: String,
    #[serde(default)]
    pub links: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paired {
    pub seq: u64,
    pub generation: u32,
    pub devices: Vec<DeviceSummary>,
    /// The account the machine that paired this browser is signed in as,
    /// as the pairing authenticated it (`pairing_payload::Checked::account`):
    /// what the /add page names (R-ONB2-13). None from a machine that sent
    /// none.
    pub account: Option<String>,
    /// Whether the pairing carried this browser's approval key for the
    /// machine to pin (D9): false when the browser had none, or the machine
    /// didn't say it reads one (an older CLI, or the byte stripped). Every
    /// machine then refuses its approvals, so /add says so.
    pub approval: bool,
    /// Whether a restore blob was sealed, for `sign_restore_blob` to
    /// publish, and if not, why, for /pair to say.
    pub restore: RestoreBlob,
}

/// What a pairing did about this browser's restore blob (D11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreBlob {
    /// Sealed, for `sign_restore_blob` to publish.
    Sealed,
    /// None: the machine that paired it said lock mode is on there.
    LockMode,
    /// None: the pairing carried no approval key, whose seed seals it.
    NoApprovalKey,
    /// None: it would be over the registry's 4096 bytes (a person with
    /// many user key generations); the pairing stands, unrestorable.
    TooLarge,
}

/// Everything the operations need once the browser is paired, loaded and
/// checked from the slots: the device list verified from entry 0, the user
/// keys held to it, and the signing key held to the browser's own entry.
struct Loaded {
    device: DeviceKey,
    signer: DeviceSigner,
    chain: Chain,
    keys: UserKeys,
    name: String,
}

enum Pairing {
    Started {
        b: Box<PairB>,
        me: NewDevice,
        a: DeviceId,
        restore: Option<Restore>,
    },
    Confirmed {
        r: Box<AwaitReply>,
        me: NewDevice,
        a: DeviceId,
        restore: Option<Restore>,
    },
}

/// What a pairing seals this browser's restore blob with (D11): the person,
/// and the key from the approval seed, never the seed itself.
struct Restore {
    person: String,
    key: restore_blob::BlobKey,
}

/// A restore under way (`restore_open`): the blob opened, nothing kept yet,
/// and its keys signing only the reads of the device list.
struct Restoring {
    contents: restore_blob::Contents,
    signer: DeviceSigner,
}

/// Who a restore blob says this browser is: the person, whose device list
/// the page reads next, and the account its pairing named.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Restored {
    pub user_id: String,
    pub account: Option<String>,
    /// The browser it restores, whose own key wrap the page reads next.
    pub device: String,
}

/// This browser's approval key put into the person's `approvalKeys` record
/// (`Browser::approval_key_put`): the PUT that writes it, and the key's
/// fingerprint, which Settings shows and `gruntas remote full` lists.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRecordPut {
    pub fingerprint: String,
    pub revision: u64,
    pub replaces: u64,
    pub request: SignedRequest,
    /// The record already holds this key as this device published it: the
    /// PUT changes nothing, and needn't be sent (the /add page's check).
    pub unchanged: bool,
}

/// An approval key published (`Browser::publish_approval_key`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalPublication {
    pub published: gruntas_core::approval::PublishedKey,
    pub fingerprint: String,
}

/// The module's one state.
pub struct Browser {
    slots: Arc<Slots>,
    keystore: Keystore,
    /// The registry's origin, fixed by the key origin when it makes the
    /// module: `scheme://host[:port]`, as the registry spells it.
    origin: String,
    pairing: Option<Pairing>,
    /// B's acknowledgement of a reply it kept: handed out by `pair_acknowledge`
    /// only once the writes that keep it have been taken.
    ack: Option<Vec<u8>>,
    loaded: Option<Loaded>,
    last_ms: i64,
    /// The central store as this browser read it (`crate::store`): none
    /// until the inbox opens it.
    store: Option<crate::store::State>,
    /// The machine names record as this browser read it (`crate::names`):
    /// none until Settings → Devices opens it.
    names: Option<crate::names::State>,
    /// The restore blob this browser's pairing sealed, until it is published.
    restore_blob: Option<Vec<u8>>,
    restoring: Option<Restoring>,
}

impl Browser {
    /// A module signing for the registry at `api_origin`.
    pub fn new(api_origin: &str) -> Result<Browser, String> {
        let origin = api_origin.to_string();
        if !origin_shaped(&origin) {
            return Err(format!(
                "{origin:?} is not a registry origin (http or https, a host, a port only when it is not the default, no path)"
            ));
        }
        let slots = Arc::new(Slots::default());
        Ok(Browser {
            keystore: Keystore::with(slots.clone()),
            slots,
            origin,
            pairing: None,
            ack: None,
            loaded: None,
            last_ms: 0,
            store: None,
            names: None,
            restore_blob: None,
            restoring: None,
        })
    }

    /// Forgets everything held, wiping it: a lock. The keys are in the
    /// slots again only when the caller loads them.
    pub fn lock(&mut self) {
        let origin = std::mem::take(&mut self.origin);
        *self = Browser::new(&origin).expect("the origin was checked when it was set");
    }

    // ------------------------------------------------------------ storage

    /// Puts a slot's bytes, as `take_writes` once gave them, back in memory.
    /// They are checked as they are used, and `state` says at once whether
    /// the keys and the list agree.
    pub fn load_slot(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String> {
        let slot = slot_named(slot)?;
        if bytes.is_empty() || bytes.len() > 1 << 20 {
            return Err("a slot is not empty and not over a megabyte".into());
        }
        self.slots.inner.write(slot, bytes)?;
        self.loaded = None;
        Ok(())
    }

    /// The writes the keystore made since the last call: for the caller to
    /// seal and keep before it relies on them (a pairing's acknowledgement
    /// goes out only after).
    pub fn take_writes(&mut self) -> Vec<SlotWrite> {
        let log = std::mem::take(&mut *self.slots.log());
        log.into_iter()
            .map(|(slot, bytes)| SlotWrite {
                slot: name_of(slot),
                bytes,
            })
            .collect()
    }

    /// What is held. Err when a slot does not read; a browser that holds
    /// nothing yet is `paired: false`.
    pub fn state(&mut self) -> Result<State, String> {
        let device = self.keystore.device()?;
        let identity = match (&device, self.keystore.holds(Slot::Signing)?) {
            (Some(d), true) => Some(Identity {
                id: d.id().to_string(),
                device_public: e2e::hex(&d.public().0),
                signing_public: e2e::hex(&self.keystore.signing_key()?.public().0),
            }),
            (Some(d), false) => Some(Identity {
                id: d.id().to_string(),
                device_public: e2e::hex(&d.public().0),
                signing_public: String::new(),
            }),
            _ => None,
        };
        let chain = self.keystore.device_list()?;
        let held = self.keystore.user_keys()?.map(|k| k.newest().generation());
        let paired = chain.is_some() && held.is_some() && self.ready().is_ok();
        let devices = match (&chain, &device) {
            (Some(c), Some(d)) => summaries(c, &d.id()),
            _ => Vec::new(),
        };
        Ok(State {
            device: identity,
            paired,
            held_generation: held,
            list_generation: chain.as_ref().map(Chain::generation),
            list_seq: chain.as_ref().map(|c| c.head().seq),
            devices,
        })
    }

    fn ready(&mut self) -> Result<&Loaded, String> {
        if self.loaded.is_none() {
            self.loaded = Some(self.load()?);
        }
        Ok(self.loaded.as_ref().expect("just loaded"))
    }

    fn load(&self) -> Result<Loaded, String> {
        let not_paired = || "this browser is not paired".to_string();
        let device = self.keystore.device()?.ok_or_else(not_paired)?;
        let chain = self.keystore.device_list()?.ok_or_else(not_paired)?;
        let me = chain
            .devices()
            .iter()
            .find(|d| d.id() == device.id())
            .ok_or("this browser is not on the device list — it was removed, or never added")?;
        if me.kind != Kind::Browser {
            return Err("this device's entry on the list is not a browser's".into());
        }
        let keys = self.keystore.user_keys()?.ok_or_else(not_paired)?;
        if keys.newest().generation() < chain.generation() {
            return Err(format!(
                "user_key_behind: the device list names user key generation {}, and this browser holds {} — take up the newer wrap first",
                chain.generation(),
                keys.newest().generation()
            ));
        }
        let keys = keys.verified_by(&chain).map_err(|e| e.0)?;
        if !self.keystore.holds(Slot::Signing)? {
            return Err("this browser holds no signing key".into());
        }
        let signing = self.keystore.signing_key()?;
        if signing.public() != me.signing {
            return Err(
                "this browser's signing key is not the one the device list names for it".into(),
            );
        }
        Ok(Loaded {
            signer: DeviceSigner::new(device.id(), signing),
            name: me.name.clone(),
            device,
            chain,
            keys,
        })
    }

    // ------------------------------------------------------------ pairing

    /// Starts pairing as device B (a browser): the hello for A. The code is
    /// consumed whatever happens next — a failed step ends the pairing, and
    /// the person asks A for a new one — so a second `pair_start` while one
    /// is open is refused, never a restart on the same code.
    ///
    /// `a_device` is the machine showing the code, as the registry routes
    /// it; a registry that lies makes the pairing fail at A.
    ///
    /// `approval_seed`, when given, is this browser's approval key's seed
    /// (the passkey's PRF under the approval salt): its fingerprint rides
    /// in the confirmation, under B's MAC, for the machine pairing this
    /// browser to pin (onboarding spec D9), when that machine's SPAKE2
    /// message says it reads one; a machine on an older CLI gets none, and
    /// the browser pairs as before. The seed is wiped here, and the
    /// key is not published: that stays `approval_key_put`'s.
    pub fn pair_start(
        &mut self,
        name: &str,
        os: &str,
        user_id: &str,
        a_device: &str,
        code: &str,
        approval_seed: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        if self.pairing.is_some() {
            self.pairing = None;
            return Err("a pairing was already open — it is ended, and its code is used up; ask for a new one".into());
        }
        if self.restoring.is_some() {
            return Err(
                "this browser is being restored from a passkey, so it does not pair".into(),
            );
        }
        if self.keystore.holds(Slot::UserKeys)? || self.keystore.holds(Slot::DeviceList)? {
            return Err(
                "this browser is paired already — remove it from Settings, then pair it again"
                    .into(),
            );
        }
        let a = DeviceId::parse(a_device).ok_or("that is not a device id")?;
        let code = PairingCode::parse(code).ok_or("that is not a pairing code")?;
        let (approval, restore) = match approval_seed {
            Some(seed) => {
                let key =
                    gruntas_core::approval::ApprovalKey::from_seed(&Zeroizing::new(seed.to_vec()))?;
                let fp: [u8; gruntas_core::pairing::APPROVAL] =
                    gruntas_core::e2e::unhex(&key.fingerprint())
                        .and_then(|f| f.try_into().ok())
                        .ok_or("the approval key's fingerprint is not 16 bytes")?;
                (
                    Some(fp),
                    Some(Restore {
                        person: user_id.into(),
                        key: restore_blob::BlobKey::from_seed(seed)?,
                    }),
                )
            }
            None => (None, None),
        };
        let device = self.keystore.device_key()?;
        let signing = self.keystore.signing_key()?;
        let me = NewDevice {
            kind: Kind::Browser,
            device: device.public(),
            signing: signing.public(),
            name: name.into(),
            os: os.into(),
        };
        let binding = Binding {
            kind: PeerKind::SamePersonDevice,
            user_id: user_id.into(),
            a_device: a,
            b_device: device.id(),
            b_kind: Kind::Browser,
        };
        let (b, hello) = match approval {
            Some(fp) => PairB::start_with_approval(binding, code, me.clone(), fp),
            None => PairB::start(binding, code, me.clone()),
        }
        .map_err(|e| e.0)?;
        self.pairing = Some(Pairing::Started {
            b: Box::new(b),
            me,
            a,
            restore,
        });
        Ok(hello)
    }

    /// A's SPAKE2 message in, B's confirmation out.
    pub fn pair_receive_spake(&mut self, msg: &[u8]) -> Result<Vec<u8>, String> {
        let Some(Pairing::Started { b, me, a, restore }) = self.pairing.take() else {
            return Err("no pairing is waiting for that message".into());
        };
        let (r, confirm) = (*b).receive_spake(msg).map_err(|e| e.0)?;
        self.pairing = Some(Pairing::Confirmed {
            r: Box::new(r),
            me,
            a,
            restore,
        });
        Ok(confirm)
    }

    /// A's sealed reply in: opened, held to the checks (the chain verifies
    /// from entry 0 and adds exactly this browser, signed by A alone, and
    /// the user key opens as the id it names), and kept in memory. The
    /// caller takes `take_writes` and seals and keeps them, and only then
    /// asks for the acknowledgement (`pair_acknowledge`): A adds this browser
    /// to the list on the strength of it.
    pub fn pair_receive_reply(&mut self, reply: &[u8]) -> Result<Paired, String> {
        let Some(Pairing::Confirmed { r, me, a, restore }) = self.pairing.take() else {
            return Err("no pairing is waiting for that message".into());
        };
        // Nothing was loaded or kept since the pairing started: what is
        // forgotten below is only what this pairing is about to replace.
        if self.keystore.holds(Slot::UserKeys)? || self.keystore.holds(Slot::DeviceList)? {
            return Err("this browser holds keys already, so the pairing is ended".into());
        }
        let device = self
            .keystore
            .device()?
            .ok_or("this browser holds no device key")?;
        if device.public() != me.device
            || !self.keystore.holds(Slot::Signing)?
            || self.keystore.signing_key()?.public() != me.signing
        {
            return Err(
                "this browser's keys changed since the pairing started, so it is ended".into(),
            );
        }
        let approval = r.carries_approval();
        let received = r.receive_reply(reply).map_err(|e| e.0)?;
        let checked = pairing_payload::check(received.payload(), a, &me, &device)?;
        self.loaded = None;
        self.keystore.forget_user_keys()?;
        let kept = self
            .keystore
            .save_user_keys(&checked.keys)
            .and_then(|()| self.keystore.save_device_list(&checked.entries).map(|_| ()));
        if let Err(e) = kept {
            let _ = self.keystore.forget_user_keys();
            return Err(e);
        }
        let (_, ack) = received.acknowledge();
        self.ack = Some(ack);
        // The restore blob (D11), unless the pairing machine said lock mode
        // is on. One that doesn't seal (over the registry's size) is none,
        // and said: the pairing stands, and this browser can't be restored.
        let me = device.id();
        let paired = Paired {
            seq: checked.chain.head().seq,
            generation: checked.chain.generation(),
            devices: summaries(&checked.chain, &me),
            account: checked.account.clone(),
            approval,
            restore: RestoreBlob::NoApprovalKey,
        };
        let (blob, said) = match restore {
            None => (None, RestoreBlob::NoApprovalKey),
            Some(_) if checked.restore_off => (None, RestoreBlob::LockMode),
            Some(r) => {
                let contents = restore_blob::Contents {
                    person: r.person,
                    account: checked.account,
                    signing: self.keystore.signing_key()?,
                    device,
                    keys: checked.keys,
                    root: checked.chain.root(),
                    head: checked.chain.head(),
                };
                match contents.seal(&r.key) {
                    Ok(b) => (Some(b), RestoreBlob::Sealed),
                    Err(_) => (None, RestoreBlob::TooLarge),
                }
            }
        };
        self.restore_blob = blob;
        Ok(Paired {
            restore: said,
            ..paired
        })
    }

    /// The PUT that keeps the restore blob this browser's pairing sealed
    /// (D11) under its passkey's credential id (unpadded base64url), signed
    /// as this browser: the body is the module's, never the caller's. None
    /// when the pairing sealed none (lock mode, or no approval key).
    pub fn sign_restore_blob(
        &mut self,
        credential_id: &str,
        now_ms: i64,
    ) -> Result<Option<SignedRequest>, String> {
        credential_shaped(credential_id)?;
        if self.restoring.is_some() {
            return Err("a browser being restored publishes no restore blob".into());
        }
        let Some(sealed) = self.restore_blob.as_ref().map(|b| e2e::hex(b)) else {
            return Ok(None);
        };
        let body = serde_json::json!({ "browser_blob": { "sealed": sealed } }).to_string();
        self.sign(
            "PUT",
            format!("{API_PREFIX}/browser_blobs/{credential_id}"),
            Some(body),
            now_ms,
        )
        .map(Some)
    }

    /// The restore blob sealed again (D11) over what this paired browser
    /// holds now: its keys, the user keys at the generation it took up, and
    /// the device list's head it verified last (the add's ceremony reads
    /// and takes the list first), under the key from `seed`, the same
    /// ceremony's approval seed. The PUT that keeps it under this browser's
    /// passkey's credential id, signed as this browser. So a registry that
    /// rolls a restoring browser's list back can hide no more than what came
    /// after this browser's last add, not everything since its pairing.
    ///
    /// The caller re-seals only a browser whose pairing sealed one (not
    /// under lock mode) and only after an add the registry took: under
    /// lock mode its claim is refused, and nothing is re-sealed.
    pub fn sign_restore_reseal(
        &mut self,
        user_id: &str,
        account: Option<&str>,
        seed: &[u8],
        credential_id: &str,
        now_ms: i64,
    ) -> Result<SignedRequest, String> {
        credential_shaped(credential_id)?;
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let key = restore_blob::BlobKey::from_seed(seed)?;
        let signing = self.paired_signing_key()?;
        let device = self
            .keystore
            .device()?
            .ok_or("this browser holds no device key")?;
        let chain = self
            .keystore
            .device_list()?
            .ok_or("this browser is not paired")?;
        let keys = self
            .keystore
            .user_keys()?
            .ok_or("this browser holds no user key")?
            .verified_by(&chain)
            .map_err(|e| e.0)?;
        if keys.newest().generation() != chain.generation() {
            return Err(format!(
                "user_key_behind: the device list names user key generation {}, and this browser holds {}",
                chain.generation(),
                keys.newest().generation()
            ));
        }
        let account = account
            .filter(|a| gruntas_core::pairing_payload::readable_account(a))
            .map(str::to_owned);
        let contents = restore_blob::Contents {
            person: user_id.into(),
            account,
            signing,
            device,
            keys,
            root: chain.root(),
            head: chain.head(),
        };
        let sealed = contents
            .seal(&key)
            .map_err(|e| format!("restore_blob_too_large: {e}"))?;
        let body =
            serde_json::json!({ "browser_blob": { "sealed": e2e::hex(&sealed) } }).to_string();
        self.sign(
            "PUT",
            format!("{API_PREFIX}/browser_blobs/{credential_id}"),
            Some(body),
            now_ms,
        )
    }

    /// The restore blob kept by this passkey's credential id, opened with
    /// the approval seed the same passkey prompt gave (D11): who it says this
    /// browser is. Nothing is kept until `restore_finish` holds it to the
    /// device list; until then the blob's keys sign only that list's reads.
    /// Only in a browser that holds no keys.
    pub fn restore_open(&mut self, seed: &[u8], sealed: &[u8]) -> Result<Restored, String> {
        for slot in [
            Slot::Device,
            Slot::Signing,
            Slot::UserKeys,
            Slot::DeviceList,
        ] {
            if self.keystore.holds(slot)? {
                return Err(
                    "this browser holds keys already, so it is not restored over them".into(),
                );
            }
        }
        if self.pairing.is_some() || self.ack.is_some() {
            return Err("a pairing is under way in this browser, so it is not restored".into());
        }
        self.restoring = None;
        let contents =
            restore_blob::Contents::open(&restore_blob::BlobKey::from_seed(seed)?, sealed)?;
        if !user_shaped(&contents.person) {
            return Err("the restore blob names no person".into());
        }
        let signer = DeviceSigner::new(
            contents.device.id(),
            gruntas_core::e2e::SigningKey::from_secret(&contents.signing.secret_bytes()[..])
                .map_err(|e| e.0)?,
        );
        let restored = Restored {
            user_id: contents.person.clone(),
            account: contents.account.clone(),
            device: contents.device.id().to_string(),
        };
        self.restoring = Some(Restoring { contents, signer });
        Ok(restored)
    }

    /// The registry's device list, held to the opened blob
    /// (`restore_blob::Contents::chain`: from its root, reaching its head,
    /// listing this browser), the user key brought up to the generation
    /// that list names with this browser's wrap of it (`wraps`, needed only
    /// when a rotation came after the blob was sealed, held as
    /// `adopt_key_generation` holds it), and only then the browser's keys,
    /// user keys and that list kept. Any refusal ends the restore, keeping
    /// nothing.
    pub fn restore_finish(
        &mut self,
        entries: &[ListEntry],
        wraps: Option<&KeyWraps>,
    ) -> Result<State, String> {
        let r = self.restoring.take().ok_or("no restore is under way")?;
        let bad =
            || "the registry served the device list in a shape gruntas does not read".to_string();
        let signed = entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    e2e::unhex(&e.entry).ok_or_else(bad)?,
                    &e2e::unhex(&e.signatures).ok_or_else(bad)?,
                )
                .map_err(|_| bad())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let chain = r.contents.chain(&signed)?;
        let held = r.contents.keys.newest();
        let keys = if held.generation() >= chain.generation() {
            UserKeys::new(
                held.clone(),
                r.contents
                    .keys
                    .wraps()
                    .map(|(_, w)| w.to_vec())
                    .collect::<Vec<_>>(),
            )
            .and_then(|k| k.verified_by(&chain))
            .map_err(|e| format!("user_key_refused: {}", e.0))?
        } else {
            let wraps = wraps.ok_or_else(|| format!("user_key_behind: the device list names user key generation {}, and the restore blob holds {} — this browser's wrap of it is needed", chain.generation(), held.generation()))?;
            if wraps.generation != chain.generation() {
                return Err(format!(
                    "the wrap is of generation {}, and the device list names {}",
                    wraps.generation,
                    chain.generation()
                ));
            }
            let bad =
                || "the registry served a key wrap in a shape gruntas does not read".to_string();
            let blob = e2e::unhex(&wraps.wrapped_key).ok_or_else(bad)?;
            let links = wraps
                .links
                .iter()
                .map(|l| e2e::unhex(l).ok_or_else(bad))
                .collect::<Result<Vec<_>, _>>()?;
            UserKeys::adopt(
                held,
                &blob,
                wraps.generation,
                chain.key_id(),
                &r.contents.device,
                links,
            )
            .and_then(|k| k.verified_by(&chain))
            .map_err(|e| format!("user_key_refused: {}", e.0))?
        };
        self.loaded = None;
        // Kept as one: a write that fails takes back the ones before it, in
        // memory and in the writes the caller is still to take, so a refusal
        // keeps nothing (`restore_open` found every slot empty).
        let before = self.slots.log().len();
        let kept = self
            .keystore
            .restore_identity(&r.contents.device, &r.contents.signing)
            .and_then(|()| self.keystore.save_user_keys(&keys))
            .and_then(|()| self.keystore.save_device_list(&signed).map(|_| ()));
        if let Err(e) = kept {
            self.slots.log().truncate(before);
            for slot in [
                Slot::Device,
                Slot::Signing,
                Slot::UserKeys,
                Slot::DeviceList,
            ] {
                let _ = self.slots.inner.remove(slot);
            }
            return Err(e);
        }
        self.state()
    }

    /// B's acknowledgement of the reply it kept, once: refused while the
    /// writes that keep it are still to be taken, so an ack never goes to A
    /// for keys that were never stored.
    pub fn pair_acknowledge(&mut self) -> Result<Vec<u8>, String> {
        if !self.slots.log().is_empty() {
            return Err("take the writes and keep them first: the acknowledgement lets the other device add this browser".into());
        }
        self.ack
            .take()
            .ok_or_else(|| "no reply is waiting to be acknowledged".into())
    }

    /// Ends a pairing: its code is used up. A reply that was kept and not yet
    /// acknowledged is forgotten again (the caller takes the removals), since
    /// A never adds a browser that did not acknowledge it, and a browser
    /// holding keys is one that cannot pair again.
    pub fn pair_cancel(&mut self) {
        self.pairing = None;
        self.restore_blob = None;
        if self.ack.take().is_some() {
            self.loaded = None;
            let _ = self.keystore.forget_user_keys();
        }
    }

    // ----------------------------------------------- the list and the key

    /// The registry's device list, verified from entry 0 against the one
    /// kept (it must reach its head and hold it, so a shorter, forked or
    /// started-over list is refused) and kept. Only a paired browser takes
    /// a list: there is no first one to trust. A list this browser is no
    /// longer on is refused, and the caller removes the browser.
    pub fn adopt_device_list(&mut self, entries: &[ListEntry]) -> Result<State, String> {
        let kept = self
            .keystore
            .device_list()?
            .ok_or("this browser is not paired")?;
        let device = self
            .keystore
            .device()?
            .ok_or("this browser holds no device key")?;
        let bad =
            || "the registry served the device list in a shape gruntas does not read".to_string();
        let signed = entries
            .iter()
            .map(|e| {
                SignedEntry::from_parts(
                    e2e::unhex(&e.entry).ok_or_else(bad)?,
                    &e2e::unhex(&e.signatures).ok_or_else(bad)?,
                )
                .map_err(|_| bad())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if signed.first().map(SignedEntry::hash) != Some(kept.root()) {
            return Err("device_list_reset: the device list was started over — this browser is not on a list it was paired to".into());
        }
        let chain = self
            .keystore
            .save_device_list(&signed)
            .map_err(|e| format!("device_list_refused: {e}"))?;
        self.loaded = None;
        if !chain.devices().iter().any(|d| d.id() == device.id()) {
            return Err("device_removed: this browser is no longer on the device list".into());
        }
        self.state()
    }

    /// A rotated user key generation, taken up: this browser's wrap of the
    /// generation the kept list names must open to the id that list commits
    /// to, and the new keys must lead back down to the key held. Only then
    /// is anything sealed under it.
    pub fn adopt_key_generation(&mut self, wraps: &KeyWraps) -> Result<State, String> {
        let chain = self
            .keystore
            .device_list()?
            .ok_or("this browser is not paired")?;
        let device = self
            .keystore
            .device()?
            .ok_or("this browser holds no device key")?;
        let held = self
            .keystore
            .user_keys()?
            .ok_or("this browser holds no user key")?;
        if wraps.generation != chain.generation() {
            return Err(format!(
                "the wrap is of generation {}, and the device list names {}",
                wraps.generation,
                chain.generation()
            ));
        }
        if held.newest().generation() >= wraps.generation {
            return Err(format!(
                "user_key_refused: this browser holds generation {} already",
                held.newest().generation()
            ));
        }
        let bad = || "the registry served a key wrap in a shape gruntas does not read".to_string();
        let blob = e2e::unhex(&wraps.wrapped_key).ok_or_else(bad)?;
        let links = wraps
            .links
            .iter()
            .map(|l| e2e::unhex(l).ok_or_else(bad))
            .collect::<Result<Vec<_>, _>>()?;
        let adopted = UserKeys::adopt(
            held.newest(),
            &blob,
            wraps.generation,
            chain.key_id(),
            &device,
            links,
        )
        .and_then(|k| k.verified_by(&chain))
        .map_err(|e| format!("user_key_refused: {}", e.0))?;
        self.keystore.save_user_keys(&adopted)?;
        self.loaded = None;
        self.state()
    }

    // ------------------------------------------------------------- opening

    /// A host's presence, opened as the device list and the user keys say.
    pub fn open_presence(&mut self, host: &str, sealed: &[u8]) -> Result<Announcement, String> {
        let host = device_id(host)?;
        let l = self.ready()?;
        presence::open(sealed, &host, &l.keys, &l.chain)
    }

    /// A host's status board, opened the same way.
    pub fn open_board(&mut self, host: &str, sealed: &[u8]) -> Result<Board, String> {
        let host = device_id(host)?;
        let l = self.ready()?;
        status::open_board(sealed, &host, &l.keys, &l.chain)
    }

    /// The answer `host` gave this browser's command `command`.
    pub fn open_answer(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<HostAnswer, String> {
        let (host, command) = (device_id(host)?, command_id(command)?);
        let l = self.ready()?;
        host_command::open_answer(sealed, &command, &host, &l.device.id(), &l.keys, &l.chain)
    }

    /// The answer record of that command, which holds an answer too big for
    /// the answer itself.
    pub fn open_answer_record(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<HostAnswer, String> {
        let (host, command) = (device_id(host)?, command_id(command)?);
        let l = self.ready()?;
        host_command::open_record(sealed, &command, &host, &l.device.id(), &l.keys, &l.chain)
    }

    // ------------------------------------------------------------- signing

    /// Signs a GET of one of the routes `allowed` names, as this browser, or
    /// the bodiless POST that claims an add link's request. A request
    /// outside them is refused; any other POST is made only by
    /// `seal_host_command` and `seal_add_machine`.
    pub fn sign_request(
        &mut self,
        method: &str,
        target: &str,
        now_ms: i64,
    ) -> Result<SignedRequest, String> {
        if let Some(r) = &self.restoring {
            // A restore under way signs the reads of its person's device
            // list and of its own wrap of their user key, and nothing else.
            let list = format!("{API_PREFIX}/users/{}/devices", r.contents.person);
            let own_key = format!("{list}/{}/key", r.contents.device.id());
            let page = target.strip_prefix(list.as_str()).is_some_and(|q| {
                q.is_empty()
                    || q.strip_prefix("?after=").is_some_and(|n| {
                        (1..=18).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
                    })
            });
            if method != "GET" || !(page || target == own_key) {
                return Err("a browser being restored signs only the reads of its device list and of its own key".into());
            }
            return self.sign_restoring(target.to_string(), now_ms);
        }
        let me = self.ready()?.device.id().to_string();
        if !allowed(method, target, &me) {
            return Err(format!(
                "the key origin signs no {method} {target}: it signs only a GET of the device list, this browser's own wrapped key, a machine's status board, a command's answer and its answer record, the assistant's records, the approval keys, the ring preferences and an add link's request, and the POST that claims that request"
            ));
        }
        self.sign(
            if method == "GET" { "GET" } else { "POST" },
            target.to_string(),
            None,
            now_ms,
        )
    }

    /// A command to host `to`, built from typed fields with the person as its
    /// origin, sealed to the person's devices, and signed as the POST that
    /// carries it. `user_id` names the person in the registry's path.
    ///
    /// The target must be a machine on the verified list: not this browser,
    /// not another browser, not the recovery kit. The user key sealed under
    /// is the generation the list names, or nothing is sealed.
    pub fn seal_host_command(
        &mut self,
        user_id: &str,
        to: &str,
        request: &CommandRequest,
        now_ms: i64,
    ) -> Result<CommandPost, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let to = device_id(to)?;
        let command = {
            let l = self.ready()?;
            let host = l
                .chain
                .devices()
                .iter()
                .find(|d| d.id() == to)
                .ok_or("that device is not on your device list")?;
            if host.kind != Kind::Device {
                return Err(
                    "a command goes to a machine, not to a browser or the recovery kit".into(),
                );
            }
            command_of(request, &l.name)?
        };
        if let CommandRequest::Continue {
            session, project, ..
        } = request
            && !self
                .store
                .as_ref()
                .is_some_and(|st| st.holds(session, project))
        {
            return Err(
                "that session holds no list of that project in the store this browser opened"
                    .into(),
            );
        }
        let id = uuid();
        let l = self.ready()?;
        let sealed = host_command::seal_command(
            &command,
            &id,
            &l.device.id(),
            &to,
            &l.keys,
            l.chain.generation(),
        )?;
        let body =
            serde_json::json!({ "command": { "id": id, "sealed": e2e::hex(&sealed) } }).to_string();
        let target = format!("{API_PREFIX}/users/{user_id}/devices/{to}/commands");
        let request = self.sign("POST", target, Some(body), now_ms)?;
        Ok(CommandPost {
            command_id: id,
            to: to.to_string(),
            request,
        })
    }

    /// `act` approved under `epoch` by the approval key from `seed` (D10):
    /// a seed only this approval's own unlock derived, never the daily
    /// one's, and held here only for the call.
    pub fn approve(
        &self,
        seed: &[u8],
        act: &gruntas_core::approval::Act,
        epoch: u64,
    ) -> Result<gruntas_core::approval::Approval, String> {
        gruntas_core::approval::ApprovalKey::from_seed(&Zeroizing::new(seed.to_vec()))?
            .approve(act, epoch)
    }

    /// The `AddMachine` act approved by the approval key from `seed` (the
    /// onboarding-link spec, D7 step 3): a seed only an unlock of its own
    /// derived, held here only for the call. Only a machine's request, and
    /// only one that lapses after `now_ms` and at most
    /// `add_machine::MAX_LIFETIME` past it, whatever the page asked.
    pub fn approve_add_machine(
        &self,
        seed: &[u8],
        act: &AddMachine,
        now_ms: i64,
    ) -> Result<gruntas_core::approval::Approval, String> {
        let expires: jiff::Timestamp = act
            .expires
            .parse()
            .map_err(|_| "the act's expiry is not a time")?;
        let (now, at) = (now_ms.div_euclid(1000), expires.as_second());
        if at <= now {
            return Err(
                "the request has expired: on the new machine, run gruntas again for a new link"
                    .into(),
            );
        }
        if at > now + add_machine::MAX_LIFETIME {
            return Err("an add is approved for at most 10 minutes".into());
        }
        act.approve(&gruntas_core::approval::ApprovalKey::from_seed(
            &Zeroizing::new(seed.to_vec()),
        )?)
    }

    /// An add's order, the act, its approval and B's `code`, sealed to the
    /// machine `to` and signed as the POST that carries it, as
    /// `seal_host_command` carries a command (D7 step 4): only from this
    /// browser, only to a machine on the verified list, only for the act's
    /// own person. The registry reads neither the act nor the code.
    pub fn seal_add_machine(
        &mut self,
        user_id: &str,
        to: &str,
        act: &AddMachine,
        approval: &gruntas_core::approval::Approval,
        code: &str,
        now_ms: i64,
    ) -> Result<CommandPost, String> {
        if !user_shaped(user_id) || act.person != user_id {
            return Err("an add is sealed for the person its act names".into());
        }
        let to = device_id(to)?;
        let code = PairingCode::parse(code).ok_or("that is not the new machine's pairing code")?;
        let id = uuid();
        let l = self.ready()?;
        let sealed = Order::new(act.clone(), approval.clone(), code).seal(
            &id,
            &l.device.id(),
            &to,
            &l.chain,
            &l.keys,
        )?;
        let body =
            serde_json::json!({ "command": { "id": id, "sealed": e2e::hex(&sealed) } }).to_string();
        let target = format!("{API_PREFIX}/users/{user_id}/devices/{to}/commands");
        let request = self.sign("POST", target, Some(body), now_ms)?;
        Ok(CommandPost {
            command_id: id,
            to: to.to_string(),
            request,
        })
    }

    /// The approval key from `seed`, its public half signed by this
    /// browser's own device key for the person `user_id` (D10): the entry
    /// it writes into the person's `approvalKeys` record, and the
    /// fingerprint it shows under Settings, from the seed itself.
    pub fn publish_approval_key(
        &mut self,
        user_id: &str,
        seed: &[u8],
    ) -> Result<ApprovalPublication, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let key = gruntas_core::approval::ApprovalKey::from_seed(&Zeroizing::new(seed.to_vec()))?;
        let me = self.ready()?.device.id();
        let signing = self.keystore.signing_key()?;
        Ok(ApprovalPublication {
            published: gruntas_core::approval::publish(user_id, &me, &signing, &key)?,
            fingerprint: key.fingerprint(),
        })
    }

    /// The approval key from `seed` (the desktop's, from a passkey ceremony
    /// of its own under the approval salt, the Telegram spec D10) published
    /// into the person's `approvalKeys` record, where `gruntas remote full`
    /// on any machine lists it to pin: `record`, as the registry holds it at
    /// its revision (none: it holds none), opened and its writer checked,
    /// this device's key put in place of any it had, sealed one revision up
    /// and signed as the PUT that replaces exactly that one. The registry
    /// can withhold the record, never put a key in it: a machine counts a
    /// key only under its device's own signature (`ApprovalKeys::listed`).
    pub fn approval_key_put(
        &mut self,
        user_id: &str,
        seed: &[u8],
        record: Option<(&[u8], u64)>,
        now_ms: i64,
    ) -> Result<ApprovalRecordPut, String> {
        use gruntas_core::approval::ApprovalKeys;
        use gruntas_core::assistant::{OpenRecord, open_record, seal_record};
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let key = gruntas_core::approval::ApprovalKey::from_seed(&Zeroizing::new(seed.to_vec()))?;
        let signing = self.paired_signing_key()?;
        let (sealed, replaces, unchanged) = {
            let l = self.ready()?;
            let me = l.device.id();
            let published = gruntas_core::approval::publish(user_id, &me, &signing, &key)?;
            let at = OpenRecord {
                person: user_id,
                keys: &l.keys,
                chain: &l.chain,
                seen: None,
                pins: &[],
                epoch: 0,
                attributed: false,
                floors: attributed::Floors::NONE,
            };
            let (current, replaces) = match record {
                None => (ApprovalKeys::default(), 0),
                Some((sealed, revision)) => {
                    let opened = open_record::<ApprovalKeys>(sealed, &at)
                        .map_err(|e| format!("the published approval keys do not open: {e}"))?;
                    if opened.revision != revision {
                        return Err(format!(
                            "the registry holds the approval keys at revision {revision}, and they carry {}",
                            opened.revision
                        ));
                    }
                    (opened.record, revision)
                }
            };
            // Every other device's key kept, even one this browser's device list
            // doesn't hold yet: a machine lists only keys its own list vouches for.
            let unchanged = current
                .keys
                .iter()
                .filter(|k| k.device == published.device)
                .eq([&published]);
            let mut keys: Vec<_> = current
                .keys
                .into_iter()
                .filter(|k| k.device != published.device)
                .collect();
            keys.push(published);
            let next = ApprovalKeys { keys };
            (
                seal_record(
                    &next,
                    user_id,
                    replaces + 1,
                    &me,
                    &signing,
                    &l.keys,
                    l.chain.generation(),
                )
                .map_err(|e| e.to_string())?,
                replaces,
                unchanged,
            )
        };
        let body = serde_json::json!({ "record": { "sealed": e2e::hex(&sealed), "revision": replaces + 1, "replaces": replaces } }).to_string();
        let request = self.sign(
            "PUT",
            format!(
                "{API_PREFIX}/users/{user_id}/records/{}",
                RecordKind::ApprovalKeys.wire()
            ),
            Some(body),
            now_ms,
        )?;
        Ok(ApprovalRecordPut {
            fingerprint: key.fingerprint(),
            revision: replaces + 1,
            replaces,
            request,
            unchanged,
        })
    }

    /// The assistant record (`sealed`, as the registry holds it at
    /// `revision`; none when it holds no attributed one) changed as `write`
    /// says (Telegram spec D11, D14), sealed one revision up and signed as
    /// the PUT that replaces exactly that revision. A step-up write takes
    /// the approval key from `seed`, which only its own unlock derived;
    /// the rest take none.
    pub fn record_write(
        &mut self,
        user_id: &str,
        sealed: Option<&[u8]>,
        revision: u64,
        write: &BrowserWrite,
        seed: Option<&[u8]>,
        now_ms: i64,
    ) -> Result<RecordPut, String> {
        use gruntas_core::assistant::{OpenRecord, Stored};
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let key = seed
            .map(|s| gruntas_core::approval::ApprovalKey::from_seed(&Zeroizing::new(s.to_vec())))
            .transpose()?;
        let signing = self.paired_signing_key()?;
        let put = {
            let l = self.ready()?;
            let me = l.device.id();
            let row = sealed.map(|b| Stored {
                revision,
                device: None,
                sealed: b.to_vec(),
            });
            let at = OpenRecord {
                person: user_id,
                keys: &l.keys,
                chain: &l.chain,
                seen: None,
                pins: &[],
                epoch: 0,
                attributed: false,
                floors: gruntas_core::assistant::attributed::Floors::NONE,
            };
            attributed::browser_put(
                row.as_ref(),
                &at,
                write,
                &me,
                &signing,
                key.as_ref(),
                now_ms,
            )?
        };
        let body = serde_json::json!({ "record": { "sealed": e2e::hex(&put.sealed), "revision": put.revision, "replaces": put.replaces } }).to_string();
        let target = format!(
            "{API_PREFIX}/users/{user_id}/records/{}",
            RecordKind::AssistantV2.wire()
        );
        let request = self.sign("PUT", target, Some(body), now_ms)?;
        Ok(RecordPut {
            revision: put.revision,
            replaces: put.replaces,
            request,
        })
    }

    /// The assistant as the Gruntas tab shows it (the Telegram spec, D9):
    /// the attributed record (`record`, as the registry holds it at
    /// `record_revision`) and the notebook (`notebook`, at its revision),
    /// each opened and its writer's signature checked, the notebook held to
    /// the designated machine as its one writer. None for either: the
    /// registry holds none. The designation is the one a machine signed;
    /// the rules, the lease and the approvals are the record's as written,
    /// whoever added them.
    pub fn open_assistant(
        &mut self,
        user_id: &str,
        record: Option<(&[u8], u64)>,
        notebook: Option<(&[u8], u64)>,
        now_ms: i64,
    ) -> Result<AssistantView, String> {
        use gruntas_core::assistant::{AssistantRecord, OpenRecord, Stored, designation, plans};
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let now = jiff::Timestamp::from_millisecond(now_ms)
            .map_err(|_| "the time is not a Unix time in milliseconds".to_string())?;
        let l = self.ready()?;
        let at = OpenRecord {
            person: user_id,
            keys: &l.keys,
            chain: &l.chain,
            seen: None,
            pins: &[],
            epoch: 0,
            attributed: true,
            floors: attributed::Floors::NONE,
        };
        let Some((sealed, revision)) = record else {
            return Ok(AssistantView::default());
        };
        let followed = attributed::open_attributed(
            &Stored {
                revision,
                device: None,
                sealed: sealed.to_vec(),
            },
            &at,
        )
        .map_err(|e| e.to_string())?;
        let written = followed.written.unwrap_or_default();
        let counted = followed.opened.record;
        let current = counted.current().cloned();
        let epoch = written.epoch;
        // The lapse: the designation's, or a later renewal's of this epoch.
        let renewed = written
            .lease
            .as_ref()
            .filter(|s| s.epoch == epoch)
            .and_then(|s| s.entry.lapses.parse::<jiff::Timestamp>().ok());
        let lapses = current
            .as_ref()
            .and_then(designation::lease_lapses)
            .into_iter()
            .chain(renewed)
            .max();
        let resumed_at = written
            .resume
            .as_ref()
            .filter(|s| s.epoch == epoch)
            .map(|s| s.entry.at.clone());
        let mut view = AssistantView {
            revision: followed.opened.revision,
            epoch,
            on: current.is_some(),
            designated: current.as_ref().map(|d| d.device.clone()),
            reach: current
                .as_ref()
                .map(|d| d.reach.clone())
                .unwrap_or_default(),
            since: current.as_ref().map(|d| d.lease_start.clone()),
            lapses: lapses.map(|t| t.to_string()),
            renewal_due: lapses.is_some_and(|t| {
                t.checked_sub(jiff::SignedDuration::from_secs(
                    designation::RENEWAL_WINDOW_SECONDS,
                ))
                .is_ok_and(|from| now >= from)
            }),
            focus: written.focus.clone(),
            brief_at: written.brief_at.clone(),
            wrap_at: written.wrap_at.clone(),
            rules: written.rules.iter().map(|r| r.entry.clone()).collect(),
            approved: written
                .plans
                .iter()
                .filter(|p| p.entry.epoch == epoch)
                .map(|p| p.entry.plan.clone())
                .collect(),
            ..AssistantView::default()
        };
        if let (Some((sealed, revision)), true) = (notebook, view.on) {
            // The notebook is held to the designation a machine signed.
            let held = AssistantRecord {
                epoch,
                designation: counted.designation.clone(),
                resumed_at: resumed_at.clone(),
                ..AssistantRecord::default()
            };
            // One that does not open (written before a move, say) leaves the
            // rest of the tab as it is, and is said.
            let n = match gruntas_core::assistant::open_notebook(
                &Stored {
                    revision,
                    device: None,
                    sealed: sealed.to_vec(),
                },
                &at,
                &held,
                false,
            ) {
                Ok(n) => n.record,
                Err(e) => {
                    view.notebook_refused = Some(e.to_string());
                    return Ok(view);
                }
            };
            view.paused = n
                .pause
                .clone()
                .filter(|p| !designation::pause_lifted(p, &held));
            let accepted = |p: &gruntas_core::assistant::RuleProposal| {
                view.rules
                    .iter()
                    .any(|r| r.project == p.project && r.kind == p.kind && r.labels == p.labels)
            };
            view.proposals = n
                .rule_proposals
                .iter()
                .filter(|p| !accepted(p))
                .cloned()
                .collect();
            view.plans = n
                .plans
                .iter()
                .filter(|p| !plans::proposal_lapsed(p, now))
                .map(|p| ShownPlan {
                    id: p.id.clone(),
                    proposed_at: p.proposed_at.clone(),
                    steps: p.steps.clone(),
                    hashes: p.hashes(),
                })
                .collect();
            view.brief = n.briefs.last().cloned();
            view.recommendations = n.recommendations;
        }
        Ok(view)
    }

    // ------------------------------------------------------- the store

    /// The central store for `user_id` as the cache `cache` keeps it (none:
    /// a first read), opened with the id key it keeps, and its view: what
    /// the inbox draws before the network answers (D20).
    pub fn store_open(
        &mut self,
        user_id: &str,
        cache: Option<&[u8]>,
        now_ms: i64,
    ) -> Result<crate::store::StoreView, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        self.store = Some(crate::store::State::load(user_id, cache));
        // A cached id key that no longer opens is read again from the registry.
        self.with_store(|state, l| {
            let _ = state.keys(None, None, &l.keys, &l.chain);
            Ok(state.view(&l.device.id(), now_ms, &l.keys, &l.chain, false))
        })
    }

    /// The store's id key record and the person's approval keys record as
    /// the registry holds them, each at its revision (none: not given),
    /// opened and kept; and the view.
    pub fn store_keys(
        &mut self,
        id_key: Option<(&[u8], u64)>,
        approval: Option<(&[u8], u64)>,
        now_ms: i64,
    ) -> Result<crate::store::StoreView, String> {
        self.with_store(|state, l| {
            state.keys(id_key, approval, &l.keys, &l.chain)?;
            Ok(state.view(&l.device.id(), now_ms, &l.keys, &l.chain, false))
        })
    }

    /// A page of the store's feed, asked `since` (the view's cursor; 0
    /// starts again from a snapshot), applied; and the view.
    pub fn store_feed(
        &mut self,
        since: u64,
        body: &[u8],
        now_ms: i64,
    ) -> Result<crate::store::StoreView, String> {
        self.with_store(|state, l| {
            if since == 0 && state.cursor() != 0 {
                state.restart();
            }
            let more = state.apply(since, body, now_ms, &l.keys, &l.chain)?;
            Ok(state.view(&l.device.id(), now_ms, &l.keys, &l.chain, more))
        })
    }

    /// The store as it is drawn now.
    pub fn store_view(&mut self, now_ms: i64) -> Result<crate::store::StoreView, String> {
        self.with_store(|state, l| Ok(state.view(&l.device.id(), now_ms, &l.keys, &l.chain, false)))
    }

    /// The store's cache, for the key origin to keep: sealed records, pins
    /// and the sealed id key, nothing that opens without the user keys.
    pub fn store_cache(&self) -> Result<Vec<u8>, String> {
        self.store
            .as_ref()
            .map(crate::store::State::bytes)
            .ok_or_else(|| "the store is not open".into())
    }

    /// The person's answer to a decision of a list the store holds, as a
    /// signed intent (central state D11, D12, D15): sealed and signed by
    /// this browser, approved by the key from `seed` (wiped by the caller),
    /// and signed as the PUT that writes it once.
    #[allow(clippy::too_many_arguments)]
    pub fn store_answer(
        &mut self,
        user_id: &str,
        list: &str,
        decision: &str,
        choice: &Choice,
        seed: Option<&[u8]>,
        via: Option<String>,
        now_ms: i64,
    ) -> Result<crate::store::AnswerPut, String> {
        let signing = self.paired_signing_key()?;
        let (id, sealed, answer) = self.with_store(|state, l| {
            if state.person() != user_id {
                return Err("the store is open for another person".into());
            }
            let by = gruntas_core::store::Writer {
                device: l.device.id(),
                signing: &signing,
                keys: &l.keys,
                current_generation: l.chain.generation(),
            };
            state.answer(list, decision, choice, seed, via, &by, &l.chain, now_ms)
        })?;
        let body = serde_json::json!({ "record": { "kind": "answer", "version": 1, "replaces": 0, "hint": "none", "sealed": e2e::hex(&sealed) } }).to_string();
        let request = self.sign(
            "PUT",
            format!("{API_PREFIX}/users/{user_id}/state/records/{id}"),
            Some(body),
            now_ms,
        )?;
        Ok(crate::store::AnswerPut { answer, request })
    }

    /// The answer `answer` was not taken by the registry: no longer shown
    /// Sent.
    pub fn store_unsent(&mut self, answer: &str) -> Result<(), String> {
        self.store
            .as_mut()
            .ok_or("the store is not open")?
            .unsent(answer);
        Ok(())
    }

    // ------------------------------------------------ the machine names

    /// The machine names record for `user_id` (the machine names spec,
    /// R-NAME-1, R-NAME-10): `kept`, the last good one the key origin kept,
    /// and `served`, the registry's now (none: it holds none), each sealed
    /// at its revision, the second held to the first's pin; and each
    /// machine on the device list as it shows, with its Tailscale default
    /// where `tailscale` gives its MagicDNS name, by device id.
    pub fn names_open(
        &mut self,
        user_id: &str,
        kept: Option<(&[u8], u64)>,
        served: Option<(&[u8], u64)>,
        tailscale: &BTreeMap<String, String>,
        now_ms: i64,
    ) -> Result<crate::names::NamesView, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        let now = jiff::Timestamp::from_millisecond(now_ms)
            .map_err(|_| "the time is not a Unix time in milliseconds".to_string())?;
        let previous = self.names.take();
        let l = self.ready()?;
        let state = crate::names::State::open(
            user_id, kept, served, tailscale, &l.keys, &l.chain, previous,
        );
        let view = state.view(now);
        self.names = Some(state);
        Ok(view)
    }

    /// `change` to the machine `device`, made by this browser (D10, D11),
    /// on the record `names_open` opened last: signed as the PUT that
    /// replaces exactly that revision, or refused in the CLI's words.
    pub fn names_write(
        &mut self,
        user_id: &str,
        device: &str,
        change: gruntas_core::machine_names::Change,
        now_ms: i64,
    ) -> Result<crate::names::NamesOutcome, String> {
        self.names_put(user_id, now_ms, |state, by, now| {
            state.write(device, change, by, now)
        })
    }

    /// The last write made again once on the record `names_open` read
    /// after the registry refused it as a conflict (R-NAME-3); a second
    /// conflict is refused as the CLI reports it.
    pub fn names_retry(
        &mut self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<crate::names::NamesOutcome, String> {
        if !self
            .names
            .as_ref()
            .is_some_and(crate::names::State::waiting)
        {
            return Err("no change to the machine names waits on a conflict".into());
        }
        self.names_put(user_id, now_ms, |state, by, now| state.retry(by, now))
    }

    fn names_put(
        &mut self,
        user_id: &str,
        now_ms: i64,
        f: impl FnOnce(
            &mut crate::names::State,
            &gruntas_core::store::Writer<'_>,
            jiff::Timestamp,
        )
            -> Result<crate::names::Written, gruntas_core::machine_names::NamesError>,
    ) -> Result<crate::names::NamesOutcome, String> {
        use crate::names::NamesOutcome;
        let now = jiff::Timestamp::from_millisecond(now_ms)
            .map_err(|_| "the time is not a Unix time in milliseconds".to_string())?;
        let signing = self.keystore.signing_key()?;
        if self.names.as_ref().is_none_or(|s| s.person() != user_id) {
            return Err("the machine names are not open for that person".into());
        }
        let mut state = self.names.take().expect("just checked");
        let done = self.ready().map(|l| {
            f(
                &mut state,
                &gruntas_core::store::Writer {
                    device: l.device.id(),
                    signing: &signing,
                    keys: &l.keys,
                    current_generation: l.chain.generation(),
                },
                now,
            )
        });
        self.names = Some(state);
        let (revision, replaces, sealed, message, ring) = match done? {
            Ok(crate::names::Written::Sealed {
                revision,
                replaces,
                sealed,
                message,
                ring,
            }) => (revision, replaces, sealed, message, ring),
            Ok(crate::names::Written::Unchanged { message }) => {
                return Ok(NamesOutcome::Unchanged { message });
            }
            Err(e) => return Ok(NamesOutcome::refused(e)),
        };
        let body = serde_json::json!({ "record": { "sealed": e2e::hex(&sealed), "revision": revision, "replaces": replaces } }).to_string();
        let request = self.sign(
            "PUT",
            format!(
                "{API_PREFIX}/users/{user_id}/records/{}",
                RecordKind::MachineNames.wire()
            ),
            Some(body),
            now_ms,
        )?;
        Ok(NamesOutcome::Signed {
            revision,
            replaces,
            request,
            message,
            ring,
        })
    }

    /// `f` over the open store and the loaded keys and list.
    fn with_store<T>(
        &mut self,
        f: impl FnOnce(&mut crate::store::State, &Loaded) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut state = self.store.take().ok_or("the store is not open")?;
        let out = self.ready().and_then(|l| f(&mut state, l));
        self.store = Some(state);
        out
    }

    /// The person's ring preferences (D8) checked, signed as the PUT that
    /// writes them to the registry, which keeps and applies them.
    pub fn sign_preferences(
        &mut self,
        user_id: &str,
        preferences: &gruntas_core::ring::Preferences,
        now_ms: i64,
    ) -> Result<SignedRequest, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        preferences.check()?;
        let body = serde_json::json!({ "preferences": preferences }).to_string();
        self.sign(
            "PUT",
            format!("{API_PREFIX}/users/{user_id}/{PREFERENCES}"),
            Some(body),
            now_ms,
        )
    }

    /// This Telegram account bound to the person (the Telegram spec, D7,
    /// D15): Telegram's launch data (`Telegram.WebApp.initData`, as Telegram
    /// gave it to the Mini App) signed as the PUT that binds it. The registry
    /// checks Telegram's own signature on it, and that it is fresh; this
    /// device's signature says it is the person's.
    pub fn sign_telegram_binding(
        &mut self,
        user_id: &str,
        init_data: &str,
        now_ms: i64,
    ) -> Result<SignedRequest, String> {
        if !user_shaped(user_id) {
            return Err("that is not a user id".into());
        }
        if init_data.is_empty()
            || init_data.len() > TELEGRAM_LAUNCH_MAX
            || init_data.chars().any(char::is_control)
        {
            return Err("that is not Telegram's launch data".into());
        }
        let body =
            serde_json::json!({ "telegram_binding": { "init_data": init_data } }).to_string();
        self.sign(
            "PUT",
            format!("{API_PREFIX}/users/{user_id}/{TELEGRAM_BINDING}"),
            Some(body),
            now_ms,
        )
    }

    /// Signs as this paired browser. Refused while a restore is under way:
    /// the blob's keys are not this browser's until `restore_finish` keeps
    /// them, and they sign only that restore's two reads (`sign_restoring`).
    fn sign(
        &mut self,
        method: &'static str,
        target: String,
        body: Option<String>,
        now_ms: i64,
    ) -> Result<SignedRequest, String> {
        if self.restoring.is_some() {
            return Err("a browser being restored signs only the reads of its device list and of its own key".into());
        }
        let at = self.stamp(now_ms)?;
        let origin = self.origin.clone();
        let l = self.ready()?;
        let signed = signed_as(
            &l.signer,
            &l.device.id().to_string(),
            &origin,
            method,
            target,
            body,
            at,
        );
        self.last_ms = at;
        Ok(signed)
    }

    /// This paired browser's signing key, for what it signs beside a
    /// request (an approval key's publication, a record, an answer). Asked
    /// first whether the browser is paired and not restoring: the keystore
    /// makes a signing key where it holds none, and one made in a browser
    /// being restored would stand in the way of the keys it restores.
    fn paired_signing_key(&mut self) -> Result<gruntas_core::e2e::SigningKey, String> {
        if self.restoring.is_some() {
            return Err("a browser being restored signs only the reads of its device list and of its own key".into());
        }
        self.ready()?;
        self.keystore.signing_key()
    }

    /// A GET signed with the restoring blob's keys: called only from
    /// `sign_request`, once it has held the target to the restore's two reads.
    fn sign_restoring(&mut self, target: String, now_ms: i64) -> Result<SignedRequest, String> {
        let at = self.stamp(now_ms)?;
        let r = self.restoring.as_ref().ok_or("no restore is under way")?;
        let signed = signed_as(
            &r.signer,
            &r.contents.device.id().to_string(),
            &self.origin,
            "GET",
            target,
            None,
            at,
        );
        self.last_ms = at;
        Ok(signed)
    }

    /// The timestamp to sign at: one past the last signed, when the clock
    /// has not moved (a signature is deterministic, and the registry refuses
    /// a second request of one shape in one millisecond as a replay). More
    /// than a second ahead means the clock stepped back, and it is taken again.
    fn stamp(&self, now_ms: i64) -> Result<i64, String> {
        if now_ms <= 0 {
            return Err("the time is not a Unix time in milliseconds".into());
        }
        Ok(if self.last_ms - now_ms > 1_000 {
            now_ms
        } else {
            now_ms.max(self.last_ms + 1)
        })
    }
}

/// A registry request signed by `signer` as `device` at `at`.
fn signed_as(
    signer: &DeviceSigner,
    device: &str,
    origin: &str,
    method: &'static str,
    target: String,
    body: Option<String>,
    at: i64,
) -> SignedRequest {
    let input = signing_input(
        method,
        &target,
        &at.to_string(),
        body.as_deref().unwrap_or("").as_bytes(),
        device,
        origin,
    );
    let signature = signer.sign(&input);
    let headers = BTreeMap::from([
        ("X-Krowk-Device", device.to_string()),
        ("X-Krowk-Timestamp", at.to_string()),
        ("X-Krowk-Signature", e2e::hex(&signature)),
        ("X-Krowk-Signature-Version", "2".to_string()),
    ]);
    SignedRequest {
        method,
        target,
        body,
        headers,
    }
}

// --------------------------------------------------------- the signing input

/// What a device signs for a registry call, as the registry rebuilds it
/// (`X-Krowk-Signature-Version: 2`): the label, the method, the request
/// target (path and query, exactly as sent), the timestamp's digits, the hex
/// SHA-256 of the body, the device's id in lowercase hex and the API origin,
/// one per line. Written here again, byte for byte as gruntas-api's
/// `signing_input`, because the browser links the core and nothing that
/// makes requests; the test beside it holds the two to one line.
pub fn signing_input(
    method: &str,
    target: &str,
    timestamp: &str,
    body: &[u8],
    device: &str,
    origin: &str,
) -> Vec<u8> {
    format!(
        "{REGISTRY_LABEL}\n{method}\n{target}\n{timestamp}\n{}\n{device}\n{origin}",
        e2e::hex(&Sha256::digest(body))
    )
    .into_bytes()
}

/// A route the key origin signs a GET of, by its target as sent: the person's
/// device list (a page of it, by `after`), this browser's own wrapped key,
/// the answer and answer record of a command sent to a device, the
/// person's assistant record and notebook, their machine names record, and
/// their ring preferences; and an add link's request by its route, which a
/// POST of no body also claims. Every
/// other target, any other method and any other query is refused; the
/// person's id is a slug, never a path of its own.
pub fn allowed(method: &str, target: &str, me: &str) -> bool {
    let (path, query) = target
        .split_once('?')
        .map_or((target, None), |(p, q)| (p, Some(q)));
    let segs: Vec<&str> = path.split('/').collect();
    // An add link's request, by its route (the onboarding-link spec, D7):
    // read, and claimed for the person with a POST of no body.
    if let (["", prefix, "pairing_links", route, rest @ ..], None) = (&segs[..], query)
        && *prefix == API_PREFIX.trim_start_matches('/')
        && gruntas_core::add_link::Route::parse(route).is_some()
    {
        return matches!((method, rest), ("GET", []) | ("POST", ["claim"]));
    }
    if method != "GET" {
        return false;
    }
    if segs.len() < 5
        || segs[..3] != ["", API_PREFIX.trim_start_matches('/'), "users"]
        || !user_shaped(segs[3])
    {
        return false;
    }
    // The person's assistant record and notebook (the Telegram spec, D9,
    // D15), and their ring preferences (D8): read whole, never a query.
    match (&segs[4..], query) {
        (["records", kind], None) => {
            return [
                RecordKind::AssistantV2.wire(),
                RecordKind::Notebook.wire(),
                RecordKind::ApprovalKeys.wire(),
                RecordKind::StoreIdKey.wire(),
                RecordKind::MachineNames.wire(),
            ]
            .contains(kind);
        }
        // The central store's feed (central state D20): a cursor and a wait.
        (["state", "feed"], Some(q)) => return feed_query(q),
        ([PREFERENCES], None) => return true,
        _ if segs[4] != "devices" => return false,
        _ => {}
    }
    match (&segs[5..], query) {
        ([], None) => true,
        // A machine's status board (D15): the Mini App's Sessions.
        ([host, "status_board"], None) => device_shaped(host),
        ([], Some(q)) => q
            .strip_prefix("after=")
            .is_some_and(|n| (1..=18).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())),
        ([id, "key"], None) => id == &me,
        ([host, "commands", id], None) | ([host, "commands", id, "answer_record"], None) => {
            device_shaped(host)
                && session_id_shaped(id)
                && !id.bytes().any(|b| b.is_ascii_uppercase())
        }
        _ => false,
    }
}

/// `since=N&wait=S`, each a whole number, the wait at most 25 seconds.
fn feed_query(q: &str) -> bool {
    let digits = |n: &str, most: usize| {
        (1..=most).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
    };
    let Some((since, wait)) = q.split_once('&') else {
        return false;
    };
    since.strip_prefix("since=").is_some_and(|n| digits(n, 18))
        && wait
            .strip_prefix("wait=")
            .is_some_and(|n| digits(n, 2) && n.parse::<u8>().is_ok_and(|w| w <= 25))
}

/// A WebAuthn credential id in unpadded base64url, 16 to 1023 bytes.
fn credential_shaped(id: &str) -> Result<(), String> {
    if (22..=1364).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(())
    } else {
        Err("that is not a passkey credential id in unpadded base64url".into())
    }
}

fn device_shaped(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A user id as a path segment: letters, digits, `_` and `-`, so it escapes
/// to itself and cannot be a path.
fn user_shaped(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// An origin as the registry spells its own: scheme, host and a port only
/// when it is not the scheme's default, lowercase, no path.
fn origin_shaped(o: &str) -> bool {
    let Some((scheme, rest)) = o.split_once("://") else {
        return false;
    };
    let (host, port, bracketed) = if let Some(r) = rest.strip_prefix('[') {
        let Some((h, after)) = r.split_once(']') else {
            return false;
        };
        match after.strip_prefix(':') {
            Some(p) => (h, Some(p), true),
            None if after.is_empty() => (h, None, true),
            None => return false,
        }
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h, Some(p), false),
            None => (rest, None, false),
        }
    };
    let host_ok = if bracketed {
        host.contains(':')
            && host
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b':' | b'.'))
    } else {
        host.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'))
    };
    let default = matches!(
        (scheme, port),
        ("https", Some("443")) | ("http", Some("80"))
    );
    matches!(scheme, "http" | "https")
        && !host.is_empty()
        && host_ok
        && port
            .is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()))
        && !default
}

// ------------------------------------------------------------- the commands

/// The person's origin: what the key origin says of its own commands. A
/// browser's `decide` names no session, and no command here names an agent.
/// `via` is a label (the Telegram spec, D10: `telegram` on what the Mini App
/// sends), never what a host checks a browser by.
fn person(browser: &str, via: &Option<String>) -> Result<Origin, String> {
    if let Some(v) = via
        && (v.is_empty() || v.chars().count() > lists::MAX_VIA || lists::clean(v) != *v)
    {
        return Err("a command's channel is empty, too long or not printable as given".into());
    }
    Ok(Origin {
        role: None,
        kind: OriginKind::Person,
        session_id: None,
        device: Some(browser.to_string()),
        attendance: None,
        via: via.clone(),
    })
}

fn command_of(r: &CommandRequest, browser: &str) -> Result<HostCommand, String> {
    let session = |s: &str| {
        session_id_shaped(s)
            .then(|| s.to_string())
            .ok_or_else(|| "that is not a session id".to_string())
    };
    Ok(match r {
        CommandRequest::Ping { session: None } => HostCommand::Ping { session: None },
        CommandRequest::Ping { session: Some(s) }
            if !s.is_empty() && s.len() <= MAX_SESSION_ID && !s.chars().any(char::is_control) =>
        {
            HostCommand::Ping {
                session: Some(s.clone()),
            }
        }
        CommandRequest::Ping { .. } => return Err("that is not a session a ping names".into()),
        CommandRequest::Lists { project, key, page } => {
            let name = |s: &Option<String>, most: usize| {
                s.as_deref().is_none_or(|s| {
                    !s.is_empty() && s.chars().count() <= most && lists::clean(s) == s
                })
            };
            let cursor = |s: &Option<String>| {
                s.as_deref().is_none_or(|s| {
                    !s.is_empty()
                        && s.len() <= host_command::MAX_CURSOR
                        && !s.chars().any(char::is_control)
                })
            };
            if !(name(project, lists::MAX_NOTE) && name(key, lists::MAX_NAME) && cursor(page)) {
                return Err("a project, a list's key or a page cursor is empty, too long or not printable as given".into());
            }
            HostCommand::Lists(ListsQuery {
                project: project.clone(),
                key: key.clone(),
                page: page.clone(),
                also: Vec::new(),
            })
        }
        CommandRequest::Decide {
            decision,
            choice,
            approval,
            via,
        } => {
            if !session_id_shaped(decision) {
                return Err("that is not a decision id".into());
            }
            match choice {
                Choice::Option(o) if !lists::OPTION_IDS.contains(&o.as_str()) => {
                    return Err("an option is named a to f".into());
                }
                Choice::Text(t)
                    if !(1..=lists::MAX_ANSWER_TEXT).contains(&lists::clean(t).chars().count()) =>
                {
                    return Err(format!(
                        "the answer is empty or longer than {} characters",
                        lists::MAX_ANSWER_TEXT
                    ));
                }
                _ => {}
            }
            HostCommand::Decide(DecideRequest {
                decision: decision.clone(),
                choice: choice.clone(),
                origin: person(browser, via)?,
                approval: approval.clone(),
            })
        }
        CommandRequest::Message {
            session: s,
            text,
            via,
        } => {
            if text.trim().is_empty() || text.len() > MAX_STEER_TEXT {
                return Err(format!(
                    "the message is empty or longer than {MAX_STEER_TEXT} bytes"
                ));
            }
            HostCommand::Message {
                session: session(s)?,
                text: text.clone(),
                origin: person(browser, via)?,
            }
        }
        CommandRequest::Interrupt { session: s, via } => HostCommand::Interrupt {
            session: session(s)?,
            origin: person(browser, via)?,
        },
        CommandRequest::Read { session: s, page } => {
            if page.as_ref().is_some_and(|p| {
                p.is_empty()
                    || p.len() > host_command::MAX_CURSOR
                    || p.chars().any(char::is_control)
            }) {
                return Err("that is not a page cursor".into());
            }
            HostCommand::Read {
                session: session(s)?,
                page: page.clone(),
            }
        }
        CommandRequest::Ring { nonce } => {
            if !(nonce.len() == 32
                && nonce
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            {
                return Err("a ring's nonce is 32 lowercase hex digits".into());
            }
            HostCommand::Ring(gruntas_core::ring::RingQuery {
                nonce: nonce.clone(),
            })
        }
        CommandRequest::Continue {
            session: s,
            project,
            via,
        } => {
            if project.is_empty()
                || project.chars().count() > lists::MAX_NOTE
                || lists::clean(project) != *project
            {
                return Err("that is not a repository a continue names".into());
            }
            HostCommand::Take {
                session_id: session(s)?,
                cwd: String::new(),
                origin: Some(person(browser, via)?),
                from_log: Some(project.clone()),
            }
        }
        CommandRequest::AssistantRequest { text } => {
            if text.trim().is_empty() || text.len() > MAX_STEER_TEXT {
                return Err(format!(
                    "the request is empty or longer than {MAX_STEER_TEXT} bytes"
                ));
            }
            HostCommand::AssistantRequest(host_command::AssistantAsk {
                text: text.clone(),
                origin: person(browser, &None)?,
            })
        }
        CommandRequest::Ledger { page } => {
            if page.as_deref().is_some_and(|p| {
                p.is_empty()
                    || p.len() > host_command::MAX_CURSOR
                    || p.chars().any(char::is_control)
            }) {
                return Err("that is not a page of the ledger".into());
            }
            HostCommand::Ledger(host_command::LedgerQuery { page: page.clone() })
        }
        CommandRequest::Lower { setting, value } => {
            if setting.rank(value).is_none() {
                return Err(format!("{value:?} is not a value of {}", setting.name()));
            }
            HostCommand::Lower {
                setting: *setting,
                value: value.clone(),
            }
        }
    })
}

// ------------------------------------------------------------------ helpers

fn device_id(s: &str) -> Result<DeviceId, String> {
    if !device_shaped(s) {
        return Err("that is not a device id".into());
    }
    DeviceId::parse(s).ok_or_else(|| "that is not a device id".into())
}

fn command_id(s: &str) -> Result<String, String> {
    (session_id_shaped(s) && !s.bytes().any(|b| b.is_ascii_uppercase()))
        .then(|| s.to_string())
        .ok_or_else(|| "that is not a command id".into())
}

/// A random UUID (version 4), lowercase, as the registry keys a command by.
fn uuid() -> String {
    let mut b = e2e::random::<16>();
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let h = e2e::hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn summaries(chain: &Chain, me: &DeviceId) -> Vec<DeviceSummary> {
    chain
        .devices()
        .iter()
        .map(|d| DeviceSummary {
            id: d.id().to_string(),
            name: d.name.clone(),
            os: d.os.clone(),
            kind: match d.kind {
                Kind::Device => "device",
                Kind::Recovery => "recovery",
                Kind::Browser => "browser",
            },
            own: d.id() == *me,
        })
        .collect()
}
