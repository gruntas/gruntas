//! The browser device's scenarios, written once against `Api` and run twice:
//! natively over `device::Browser`, and in WebAssembly (`wasm-bindgen-test`)
//! over the exported `BrowserDevice`, which is the module itself. The
//! machines on the other side are the core's own: a host sealing what the
//! browser opens and opening what it seals, and device A of a pairing.

#![allow(dead_code)]

use gruntas_core::device_chain::{Chain, Change, Kind, SignedEntry, Subject};
use gruntas_core::e2e::{self, DeviceId, DeviceKey, Label, SigningKey};
use gruntas_core::host_command::{self, HostAnswer};
use gruntas_core::pairing::{NewDevice, PairA, PeerKind};
use gruntas_core::pairing_payload;
use gruntas_core::presence::{self, Announcement};
use gruntas_core::status::{self, Board};
use gruntas_core::user_key::UserKeys;
use serde_json::{Value, json};

pub const USER: &str = "7d1f0a52-6a7b-4c0e-9d4b-1f0a526a7b4c";
pub const ORIGIN: &str = "https://api.gruntas.com";
const T: u64 = 1_790_000_000;
pub const NOW: i64 = 1_790_000_000_000;

/// What the module is, as the scenarios use it. Errors are the module's
/// words; values are JSON, as the bridge writes them.
pub trait Api: Sized {
    fn new(origin: &str) -> Result<Self, String>;
    fn load_slot(&mut self, slot: &str, bytes: &[u8]) -> Result<(), String>;
    fn take_writes(&mut self) -> Vec<(String, Option<Vec<u8>>)>;
    fn state(&mut self) -> Result<Value, String>;
    fn pair_start(
        &mut self,
        name: &str,
        os: &str,
        user: &str,
        a: &str,
        code: &str,
    ) -> Result<Vec<u8>, String>;
    fn pair_start_with_approval(
        &mut self,
        name: &str,
        os: &str,
        user: &str,
        a: &str,
        code: &str,
        seed: &[u8],
    ) -> Result<Vec<u8>, String>;
    fn pair_receive_spake(&mut self, m: &[u8]) -> Result<Vec<u8>, String>;
    fn pair_receive_reply(&mut self, m: &[u8]) -> Result<Value, String>;
    fn pair_acknowledge(&mut self) -> Result<Vec<u8>, String>;
    fn pair_cancel(&mut self);
    fn sign_restore_blob(&mut self, credential_id: &str, now: i64) -> Result<Value, String>;
    fn sign_restore_reseal(
        &mut self,
        user: &str,
        account: Option<&str>,
        seed: &[u8],
        credential_id: &str,
        now: i64,
    ) -> Result<Value, String>;
    fn restore_open(&mut self, seed: &[u8], sealed: &[u8]) -> Result<Value, String>;
    fn restore_finish(
        &mut self,
        entries: &[SignedEntry],
        wraps: Option<Value>,
    ) -> Result<Value, String>;
    fn adopt_device_list(&mut self, entries: &[SignedEntry]) -> Result<Value, String>;
    fn adopt_key_generation(&mut self, wraps: Value) -> Result<Value, String>;
    fn open_presence(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String>;
    fn open_board(&mut self, host: &str, sealed: &[u8]) -> Result<Value, String>;
    fn open_answer(&mut self, command: &str, host: &str, sealed: &[u8]) -> Result<Value, String>;
    fn open_answer_record(
        &mut self,
        command: &str,
        host: &str,
        sealed: &[u8],
    ) -> Result<Value, String>;
    fn sign_request(&mut self, method: &str, target: &str, now: i64) -> Result<Value, String>;
    fn sign_telegram_binding(
        &mut self,
        user: &str,
        init_data: &str,
        now: i64,
    ) -> Result<Value, String>;
    fn sign_preferences(
        &mut self,
        user: &str,
        preferences: Value,
        now: i64,
    ) -> Result<Value, String>;
    fn seal_host_command(
        &mut self,
        user: &str,
        to: &str,
        command: Value,
        now: i64,
    ) -> Result<Value, String>;
    fn approve(&mut self, seed: &[u8], act: Value, epoch: u64) -> Result<Value, String>;
    fn publish_approval_key(&mut self, user: &str, seed: &[u8]) -> Result<Value, String>;
    fn approval_key_put(
        &mut self,
        user: &str,
        seed: &[u8],
        record: Option<(&[u8], u64)>,
    ) -> Result<Value, String>;
    fn record_write(
        &mut self,
        user: &str,
        sealed: Option<&[u8]>,
        revision: u64,
        write: Value,
        seed: &[u8],
        now: i64,
    ) -> Result<Value, String>;
    fn permission_input_hash(
        &self,
        session: &str,
        tool: &str,
        input: Value,
    ) -> Result<String, String>;
    fn open_assistant(
        &mut self,
        user: &str,
        record: Option<(&[u8], u64)>,
        notebook: Option<(&[u8], u64)>,
    ) -> Result<Value, String>;
    fn names_open(
        &mut self,
        user: &str,
        kept: Option<(&[u8], u64)>,
        record: Option<(&[u8], u64)>,
        tailscale: Value,
        now: i64,
    ) -> Result<Value, String>;
    fn names_write(
        &mut self,
        user: &str,
        device: &str,
        change: Value,
        now: i64,
    ) -> Result<Value, String>;
    fn names_retry(&mut self, user: &str, now: i64) -> Result<Value, String>;
    fn approve_add_machine(&mut self, seed: &[u8], act: Value, now: i64) -> Result<Value, String>;
    fn seal_add_machine(
        &mut self,
        user: &str,
        to: &str,
        act: Value,
        approval: Value,
        code: &str,
        now: i64,
    ) -> Result<Value, String>;
    fn lock(&mut self);
}

pub struct Dev {
    pub key: DeviceKey,
    pub signing: SigningKey,
    pub name: &'static str,
    pub kind: Kind,
}

impl Dev {
    fn new(name: &'static str, kind: Kind) -> Dev {
        Dev {
            key: DeviceKey::generate(),
            signing: SigningKey::generate(),
            name,
            kind,
        }
    }
    pub fn id(&self) -> DeviceId {
        self.key.id()
    }
    pub fn subject(&self) -> Subject {
        Subject {
            kind: self.kind,
            name: self.name.into(),
            os: "linux".into(),
            device: self.key.public(),
            signing: self.signing.public(),
        }
    }
}

/// The person's side: two machines and a recovery kit on the list, the
/// first machine (`host`) holding the keys it signs and seals with.
pub struct World {
    pub host: Dev,
    pub second: Dev,
    pub kit: Dev,
    pub chain: Chain,
    pub entries: Vec<SignedEntry>,
    pub keys: UserKeys,
    /// The host runs a CLI from before B06: its SPAKE2 message to a browser
    /// doesn't say it reads an approval key.
    pub older_host: bool,
    /// Lock mode is on at the host (D9): it tells the browser it pairs to
    /// keep no restore blob (D11).
    pub lock_mode: bool,
}

impl World {
    pub fn new() -> World {
        World::named("studio", "laptop", &[]).0
    }

    /// A world whose machines are named `host`, `second` and each of
    /// `more`, which are returned.
    pub fn named(
        host: &'static str,
        second: &'static str,
        more: &[&'static str],
    ) -> (World, Vec<Dev>) {
        let (host, second, kit) = (
            Dev::new(host, Kind::Device),
            Dev::new(second, Kind::Device),
            Dev::new("kit", Kind::Recovery),
        );
        let more: Vec<Dev> = more.iter().map(|n| Dev::new(n, Kind::Device)).collect();
        let (chain, first) = Chain::start(
            host.subject(),
            &host.signing,
            Some((kit.subject(), &kit.signing)),
            T,
        )
        .unwrap();
        let adds = std::iter::once(&second)
            .chain(&more)
            .map(|d| Change::Add(d.subject()))
            .collect();
        let (chain, added) = chain
            .batch(&first.newest, adds, host.id(), &host.signing, T)
            .unwrap();
        let entries = [first.entries, added.entries].concat();
        (
            World {
                host,
                second,
                kit,
                chain,
                entries,
                keys: UserKeys::new(added.newest, added.links).unwrap(),
                older_host: false,
                lock_mode: false,
            },
            more,
        )
    }

    /// Pairs `browser` (a fresh `Api`) as device B against this world's host:
    /// the whole exchange, with the module's writes kept as the key origin
    /// would, and A acknowledged. Returns the browser's new device id.
    pub fn pair<A: Api>(
        &mut self,
        b: &mut A,
        code_typed: Option<&str>,
        kept: &mut Kept,
    ) -> Result<String, String> {
        self.pair_carrying(b, code_typed, kept, None)
            .map(|(id, _)| id)
    }

    /// `pair`, the browser carrying the approval key from `seed` when
    /// given; also returns A's `Paired`.
    pub fn pair_carrying<A: Api>(
        &mut self,
        b: &mut A,
        code_typed: Option<&str>,
        kept: &mut Kept,
        seed: Option<&[u8]>,
    ) -> Result<(String, gruntas_core::pairing::Paired), String> {
        let a = PairA::new(PeerKind::SamePersonDevice, USER, self.host.id()).unwrap();
        let code = a.code().to_string();
        let (host, typed) = (
            self.host.id().to_string(),
            code_typed.unwrap_or(&code).to_string(),
        );
        let hello = match seed {
            Some(seed) => {
                b.pair_start_with_approval("Firefox", "linux", USER, &host, &typed, seed)?
            }
            None => b.pair_start("Firefox", "linux", USER, &host, &typed)?,
        };
        let (await_confirm, spake) = a.receive_hello(&hello).map_err(|e| e.0)?;
        let spake = if self.older_host {
            &spake[..spake.len() - 1]
        } else {
            &spake[..]
        };
        let confirm = b.pair_receive_spake(spake)?;
        let confirmed = await_confirm.receive_confirm(&confirm).map_err(|e| e.0)?;
        let new = confirmed.device().clone();
        let browser = Subject {
            kind: Kind::Browser,
            name: new.name.clone(),
            os: new.os.clone(),
            device: new.device,
            signing: new.signing,
        };
        let (next, batch) = self
            .chain
            .batch(
                self.keys.newest(),
                vec![Change::Add(browser)],
                self.host.id(),
                &self.host.signing,
                T + 1,
            )
            .unwrap();
        let all = [self.entries.clone(), batch.entries.clone()].concat();
        let wrap = &batch.wraps.iter().find(|(d, _)| *d == new.id()).unwrap().1;
        // A browser carrying its approval key is told the account, as `devices add` tells it.
        let account = seed.map(|_| "ada@example.com");
        let payload = pairing_payload::seal(
            &all,
            &self.keys,
            next.generation(),
            wrap,
            &self.host.signing.public(),
            account,
            self.lock_mode,
            &[],
        );
        let (await_ack, reply) = confirmed.approve(&payload).map_err(|e| e.0)?;
        let paired = b.pair_receive_reply(&reply)?;
        assert_eq!(
            paired["account"],
            json!(account),
            "the module hands on the account the pairing named"
        );
        // What the pairing did about the restore blob, said for /pair: sealed
        // with the approval key, never under lock mode.
        let said = match (seed, self.lock_mode) {
            (None, _) => "noApprovalKey",
            (Some(_), true) => "lockMode",
            (Some(_), false) => "sealed",
        };
        assert_eq!(paired["restore"], said);
        // The ack waits for the writes that keep the keys: asked before they
        // are taken it is refused, and after, it is the ack A checks.
        assert!(
            b.pair_acknowledge()
                .unwrap_err()
                .contains("take the writes")
        );
        kept.keep(b.take_writes());
        let ack = b.pair_acknowledge()?;
        assert!(b.pair_acknowledge().is_err(), "an ack is handed out once");
        let carried = paired["approval"].clone();
        let paired = await_ack.receive_ack(&ack).map_err(|e| e.0)?;
        // B says whether its pairing carried the key exactly when A got one.
        assert_eq!(
            carried,
            json!(paired.approval().is_some()),
            "the module says whether the key was carried"
        );
        self.chain = next;
        self.entries = all;
        Ok((new.id().to_string(), paired))
    }

    pub fn announcement(&self) -> Announcement {
        Announcement {
            device: self.host.id().to_string(),
            name: "studio".into(),
            os: "linux".into(),
            version: "0.31.0".into(),
            online_since_ms: NOW,
            instances: Vec::new(),
            directories: vec!["/home/me/app".into()],
            sessions: vec!["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".into()],
            capacity: None,
            repositories: Vec::new(),
            accepting: true,
            not_accepting_reason: None,
            steer: None,
            form: Some(presence::Form::Laptop),
            capabilities: Vec::new(),
            assistant_record: 0,
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        }
    }

    pub fn board(&self) -> Board {
        Board {
            device: self.host.id().to_string(),
            published_at: "2026-11-30T06:00:00Z".into(),
            sessions: vec!["0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".into()],
            tasks: Vec::new(),
            load_history: vec![
                status::LoadSample {
                    at: "2026-11-30T05:40:00Z".into(),
                    in_use: 1,
                    total: 4,
                    percent: 25,
                },
                status::LoadSample {
                    at: "2026-11-30T05:50:00Z".into(),
                    in_use: 3,
                    total: 4,
                    percent: 75,
                },
            ],
        }
    }
}

/// The browser's slots as the key origin would keep them: the last write of
/// each, replayed into a fresh module as `load_slot`s.
#[derive(Default)]
pub struct Kept(pub Vec<(String, Vec<u8>)>);

impl Kept {
    pub fn keep(&mut self, writes: Vec<(String, Option<Vec<u8>>)>) {
        for (slot, bytes) in writes {
            self.0.retain(|(s, _)| *s != slot);
            if let Some(b) = bytes {
                self.0.push((slot, b));
            }
        }
    }
    pub fn load<A: Api>(&self) -> A {
        let mut a = A::new(ORIGIN).unwrap();
        for (slot, bytes) in &self.0 {
            a.load_slot(slot, bytes).unwrap();
        }
        a
    }
}

pub fn paired<A: Api>(w: &mut World) -> (A, Kept, String) {
    let mut b = A::new(ORIGIN).unwrap();
    let mut kept = Kept::default();
    let id = w.pair(&mut b, None, &mut kept).unwrap();
    (A::load_from(&kept), kept, id)
}

trait LoadFrom: Api {
    fn load_from(k: &Kept) -> Self {
        k.load()
    }
}
impl<A: Api> LoadFrom for A {}

// ---------------------------------------------------------------- scenarios

/// The pairing's keys survive a restart as the slots alone, and what machines
/// sealed opens: a presence, a board, an answer and an answer record.
pub fn pairs_keeps_and_opens<A: Api>() {
    let mut w = World::new();
    let (mut b, kept, id) = paired::<A>(&mut w);
    let slots: Vec<&str> = kept.0.iter().map(|(s, _)| s.as_str()).collect();
    assert!(
        ["device", "signing", "user-keys", "device-list"]
            .iter()
            .all(|s| slots.contains(s)),
        "{slots:?}"
    );
    let s = b.state().unwrap();
    assert_eq!(s["paired"], true);
    assert_eq!(s["device"]["id"], id.as_str());
    assert_eq!(s["heldGeneration"], 1);
    let kinds: Vec<&str> = s["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["device", "recovery", "device", "browser"]);
    assert!(s["devices"][3]["own"].as_bool().unwrap());

    let host = w.host.id();
    let generation = w.chain.generation();
    let presence = presence::seal(&w.announcement(), &w.keys, generation, &host).unwrap();
    let opened = b.open_presence(&host.to_string(), &presence).unwrap();
    assert_eq!(opened["name"], "studio");
    assert_eq!(opened["accepting"], true);
    // IC01: the machine's form opens with its presence, and is absent when it did not say.
    assert_eq!(opened["form"], "laptop");
    let unsaid = presence::seal(
        &Announcement {
            form: None,
            ..w.announcement()
        },
        &w.keys,
        generation,
        &host,
    )
    .unwrap();
    assert!(
        !b.open_presence(&host.to_string(), &unsaid)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("form")
    );
    let board = status::seal_board(&w.board(), &w.keys, generation, &host).unwrap();
    let opened = b.open_board(&host.to_string(), &board).unwrap();
    assert_eq!(opened["device"], host.to_string());
    // IC01: the load history opens with the board, in the typings' names.
    assert_eq!(
        opened["loadHistory"],
        json!([{"at": "2026-11-30T05:40:00Z", "inUse": 1, "total": 4, "percent": 25}, {"at": "2026-11-30T05:50:00Z", "inUse": 3, "total": 4, "percent": 75}])
    );
    let bare = status::seal_board(
        &Board {
            load_history: Vec::new(),
            ..w.board()
        },
        &w.keys,
        generation,
        &host,
    )
    .unwrap();
    assert!(
        !b.open_board(&host.to_string(), &bare)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("loadHistory")
    );

    let me = DeviceId::parse(&id).unwrap();
    let cid = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
    let answer = HostAnswer::Delivered {
        session: "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f".into(),
    };
    let sealed = host_command::seal_answer(&answer, cid, &host, &me, &w.keys, generation).unwrap();
    assert_eq!(
        b.open_answer(cid, &host.to_string(), &sealed).unwrap()["type"],
        "delivered"
    );
    let record = host_command::seal_record(
        &HostAnswer::Refused {
            code: "no_session".into(),
            message: "no".into(),
        },
        cid,
        &host,
        &me,
        &w.keys,
        generation,
    )
    .unwrap();
    assert_eq!(
        b.open_answer_record(cid, &host.to_string(), &record)
            .unwrap()["code"],
        "no_session"
    );
    // An answer bound to another command, or opened as the other kind, does not open.
    assert!(
        b.open_answer(
            "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2c",
            &host.to_string(),
            &sealed
        )
        .is_err()
    );
    assert!(
        b.open_answer_record(cid, &host.to_string(), &sealed)
            .is_err()
    );
    // A presence sealed by a device not on the list, or about another, does not open.
    let stranger = Dev::new("stranger", Kind::Device);
    let theirs = presence::seal(
        &Announcement {
            device: stranger.id().to_string(),
            name: "x".into(),
            ..w.announcement()
        },
        &w.keys,
        generation,
        &stranger.id(),
    )
    .unwrap();
    assert!(
        b.open_presence(&stranger.id().to_string(), &theirs)
            .is_err()
    );
    assert!(b.open_presence(&host.to_string(), &board).is_err());
}

/// Nothing is held until a pairing: every operation refuses, and the module
/// keeps nothing it was not given.
pub fn unpaired_does_nothing<A: Api>() {
    let mut b = A::new(ORIGIN).unwrap();
    assert_eq!(b.state().unwrap()["paired"], false);
    assert!(b.state().unwrap()["device"].is_null());
    let host = "00112233445566778899aabbccddeeff";
    assert!(b.open_presence(host, b"x").is_err());
    assert!(
        b.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
            .is_err()
    );
    assert!(
        b.seal_host_command(USER, host, json!({"type": "ping"}), NOW)
            .is_err()
    );
    // The first list is trusted from nowhere: only a pairing makes one.
    let w = World::new();
    assert!(
        b.adopt_device_list(&w.entries)
            .unwrap_err()
            .contains("not paired")
    );
    assert!(b.take_writes().is_empty());
    assert!(
        A::new("https://api.gruntas.com/v1").is_err(),
        "an origin has no path"
    );
    assert!(
        A::new("https://API.gruntas.com").is_err(),
        "an origin is lowercase"
    );
    assert!(
        A::new("https://api.gruntas.com:443").is_err(),
        "a default port is not spelled"
    );
    assert!(A::new("http://api.gruntas.localhost:3000").is_ok());
    // The account key is not a slot a browser keeps, nor any other name.
    assert!(b.load_slot("account", b"{}").is_err());
    assert!(b.load_slot("../device", b"{}").is_err());
}

/// The pairing's order, and a code used up: one start, in order, ended by a
/// cancel or a failure; a wrong code fails at A and never keeps a thing.
pub fn pairing_steps_are_in_order_and_codes_are_used_up<A: Api>() {
    let w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    let host = w.host.id().to_string();
    assert!(b.pair_receive_spake(b"x").is_err());
    assert!(b.pair_receive_reply(b"x").is_err());
    b.pair_start("Firefox", "linux", USER, &host, "ABCD-EFGH")
        .unwrap();
    assert!(
        b.pair_start("Firefox", "linux", USER, &host, "ABCD-EFGH")
            .unwrap_err()
            .contains("used up"),
        "a second start on an open pairing is refused, and ends it"
    );
    assert!(
        b.pair_receive_reply(b"x").is_err(),
        "no pairing is open any more"
    );
    b.pair_start("Firefox", "linux", USER, &host, "ABCD-EFGH")
        .unwrap();
    b.pair_cancel();
    assert!(b.pair_receive_spake(b"x").is_err());
    assert!(
        b.pair_start("Firefox", "linux", USER, "nope", "ABCD-EFGH")
            .is_err()
    );
    assert!(
        b.pair_start("Firefox", "linux", USER, &host, "short")
            .is_err()
    );
    assert!(
        b.pair_start("", "linux", USER, &host, "ABCD-EFGH").is_err(),
        "a name is printable text"
    );
    // The wrong code: A refuses B's confirmation, and B holds no keys.
    let mut w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    // (A's own code is one in 30^8; "2222-2222" is not it.)
    assert!(
        w.pair(&mut b, Some("2222-2222"), &mut Kept::default())
            .is_err()
    );
    let s = b.state().unwrap();
    assert_eq!(s["paired"], false);
    assert!(s["heldGeneration"].is_null());
    // A reply that adds another device than this browser is refused, and kept nowhere.
    let (mut w, mut b) = (World::new(), A::new(ORIGIN).unwrap());
    let a = PairA::new(PeerKind::SamePersonDevice, USER, w.host.id()).unwrap();
    let code = a.code().to_string();
    let hello = b
        .pair_start("Firefox", "linux", USER, &host_of(&w), &code)
        .unwrap();
    let (ac, spake) = a.receive_hello(&hello).unwrap();
    let confirmed = ac
        .receive_confirm(&b.pair_receive_spake(&spake).unwrap())
        .unwrap();
    let other = Dev::new("intruder", Kind::Browser);
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Add(other.subject())],
            w.host.id(),
            &w.host.signing,
            T + 1,
        )
        .unwrap();
    let all = [w.entries.clone(), batch.entries.clone()].concat();
    let wrap = &batch
        .wraps
        .iter()
        .find(|(d, _)| *d == other.id())
        .unwrap()
        .1;
    let payload = pairing_payload::seal(
        &all,
        &w.keys,
        next.generation(),
        wrap,
        &w.host.signing.public(),
        None,
        false,
        &[],
    );
    let (_, reply) = confirmed.approve(&payload).unwrap();
    assert!(b.pair_receive_reply(&reply).is_err());
    assert_eq!(b.state().unwrap()["paired"], false);
    let mut k = Kept::default();
    k.keep(b.take_writes());
    assert!(
        !k.0.iter()
            .any(|(s, _)| s == "user-keys" || s == "device-list"),
        "nothing of the refused reply is kept"
    );
    assert!(
        b.pair_acknowledge().is_err(),
        "no ack for a reply that was refused"
    );
    let _ = &mut w;
}

fn host_of(w: &World) -> String {
    w.host.id().to_string()
}

/// A paired browser is paired once: pairing again is refused until it is
/// removed (the key origin clears its slots).
pub fn a_paired_browser_does_not_pair_again<A: Api>() {
    let mut w = World::new();
    let (mut b, _, _) = paired::<A>(&mut w);
    assert!(
        b.pair_start("Firefox", "linux", USER, &host_of(&w), "ABCD-EFGH")
            .unwrap_err()
            .contains("paired already")
    );
}

/// Lock wipes what is held; loading the slots again brings it back.
pub fn lock_wipes_and_the_slots_restore<A: Api>() {
    let mut w = World::new();
    let (mut b, kept, _) = paired::<A>(&mut w);
    b.lock();
    assert_eq!(b.state().unwrap()["paired"], false);
    assert!(
        b.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
            .is_err()
    );
    for (slot, bytes) in &kept.0 {
        b.load_slot(slot, bytes).unwrap();
    }
    assert_eq!(b.state().unwrap()["paired"], true);
    assert!(
        b.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
            .is_ok()
    );
    // A slot that does not read is named, and nothing else is signed with it.
    let mut c = A::new(ORIGIN).unwrap();
    c.load_slot("device", b"not json").unwrap();
    assert!(c.state().is_err());
}

/// Telegram's launch data signed as the PUT that binds this Telegram
/// account to the person (Telegram spec D15): the binding's route, the launch
/// data whole in the body, over the registry's lines; never from an unpaired
/// device, for a malformed user, or with launch data that can't be Telegram's.
pub fn signs_a_telegram_binding_as_the_put_that_binds_it<A: Api>() {
    let mut unpaired = A::new(ORIGIN).unwrap();
    let init = "query_id=AAH&user=%7B%22id%22%3A4242%7D&auth_date=1800000000&signature=abc&hash=0";
    assert!(
        unpaired.sign_telegram_binding(USER, init, NOW).is_err(),
        "no device, no binding"
    );
    let mut w = World::new();
    let (mut b, _, id) = paired::<A>(&mut w);
    let mine = w
        .chain
        .devices()
        .iter()
        .find(|d| d.id().to_string() == id)
        .unwrap()
        .signing;
    let r = b.sign_telegram_binding(USER, init, NOW).unwrap();
    let target = format!("/v1/users/{USER}/telegram_binding");
    assert_eq!(
        (r["method"].as_str(), r["target"].as_str()),
        (Some("PUT"), Some(target.as_str()))
    );
    let body = r["body"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({ "telegram_binding": { "init_data": init } })
    );
    let h = &r["headers"];
    let digest = e2e::hex(&<sha2::Sha256 as sha2::Digest>::digest(body.as_bytes()));
    let lines = format!(
        "krowk/registry/v2\nPUT\n{target}\n{}\n{digest}\n{id}\n{ORIGIN}",
        h["X-Krowk-Timestamp"].as_str().unwrap()
    );
    assert!(e2e::verify_registry_request(
        &mine.0,
        &e2e::unhex(h["X-Krowk-Signature"].as_str().unwrap()).unwrap(),
        lines.as_bytes()
    ));
    for bad in ["", "a\nb", &"x".repeat(4097)] {
        assert!(b.sign_telegram_binding(USER, bad, NOW).is_err(), "{bad:?}");
    }
    assert!(b.sign_telegram_binding("../x", init, NOW).is_err());
}

/// The registry signs the lines the registry rebuilds, only for the routes
/// the key origin may ask, with the origin it was made with.
pub fn signs_only_the_allowed_requests_over_the_registrys_lines<A: Api>() {
    let mut w = World::new();
    let (mut b, _, id) = paired::<A>(&mut w);
    let host = w.host.id().to_string();
    let cid = "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b";
    let mine = w
        .chain
        .devices()
        .iter()
        .find(|d| d.id().to_string() == id)
        .unwrap()
        .signing;
    let ok = [
        format!("/v1/users/{USER}/devices"),
        format!("/v1/users/{USER}/devices?after=12"),
        format!("/v1/users/{USER}/devices/{id}/key"),
        format!("/v1/users/{USER}/devices/{host}/commands/{cid}"),
        format!("/v1/users/{USER}/devices/{host}/commands/{cid}/answer_record"),
        format!("/v1/users/{USER}/devices/{host}/status_board"),
        format!("/v1/users/{USER}/records/notebook"),
        format!("/v1/users/{USER}/records/assistantV2"),
    ];
    for (i, target) in ok.iter().enumerate() {
        let r = b.sign_request("GET", target, NOW).unwrap();
        assert_eq!(r["target"], target.as_str());
        assert!(r["body"].is_null());
        let h = &r["headers"];
        assert_eq!(h["X-Krowk-Device"], id.as_str());
        assert_eq!(h["X-Krowk-Signature-Version"], "2");
        // The timestamp moves on at each signing, though the clock did not.
        assert_eq!(
            h["X-Krowk-Timestamp"],
            (NOW + i as i64).to_string().as_str()
        );
        let lines = format!(
            "krowk/registry/v2\nGET\n{target}\n{}\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n{id}\n{ORIGIN}",
            NOW + i as i64
        );
        assert!(
            e2e::verify_registry_request(
                &mine.0,
                &e2e::unhex(h["X-Krowk-Signature"].as_str().unwrap()).unwrap(),
                lines.as_bytes()
            ),
            "{target}"
        );
    }
    for refused in [
        ("POST", format!("/v1/users/{USER}/devices")),
        ("PUT", format!("/v1/users/{USER}/devices/{id}/key")),
        ("GET", format!("/v1/users/{USER}/devices/{host}/key")),
        ("GET", format!("/v1/users/{USER}/devices?after=x")),
        ("GET", format!("/v1/users/{USER}/devices?after=1&x=2")),
        ("GET", format!("/v1/users/{USER}/devices/{host}/commands")),
        (
            "GET",
            format!("/v1/users/{USER}/devices/{host}/commands/{cid}/other"),
        ),
        (
            "GET",
            format!("/v1/users/{USER}/devices/{host}/commands/../{cid}"),
        ),
        (
            "GET",
            format!("/v1/users/{USER}/devices/{host}/commands/{cid}?x=1"),
        ),
        ("GET", format!("/v1/users/{USER}/devices/../devices")),
        ("GET", "/v1/users/../devices".to_string()),
        ("GET", format!("/v1/users/{USER}/devices/{id}/key/")),
        ("GET", format!("/v1/users/{USER}/pairings")),
        ("GET", format!("/v1/users/{USER}/sessions/x")),
        ("GET", "/v1/key".to_string()),
        ("GET", format!("/v1/users/{USER}/leases")),
        ("GET", format!("//v1/users/{USER}/devices")),
        ("GET", format!("/v1/users/{USER}/devices\n")),
        (
            "GET",
            format!("https://evil.example/v1/users/{USER}/devices"),
        ),
        ("GET", format!("/v2/users/{USER}/devices")),
        ("GET", format!("/v1/users/{USER}/devices?after=")),
        (
            "GET",
            format!("/v1/users/{USER}/devices?after=1234567890123456789"),
        ),
        ("GET", format!("/v1/users/{USER}/devices?after=1?after=2")),
        ("GET", format!("/v1/users/{USER}/devices#x")),
        ("GET", "/v1/users/%75ser/devices".to_string()),
        (
            "GET",
            format!(
                "/v1/users/{USER}/devices/{}/commands/{cid}",
                host.to_uppercase()
            ),
        ),
        (
            "GET",
            format!(
                "/v1/users/{USER}/devices/{host}/commands/{}",
                cid.to_uppercase()
            ),
        ),
        ("GET", "/v1/users/u\u{e9}/devices".to_string()),
        ("GET", format!("/v1/users/{USER}@evil/devices")),
        ("GET", format!("/v1/users/{USER}/devices/{id}/key?x=1")),
        (
            "GET",
            format!("/v1/users/{USER}/devices/{host}/status_board?x=1"),
        ),
        (
            "GET",
            format!(
                "/v1/users/{USER}/devices/{}/status_board",
                host.to_uppercase()
            ),
        ),
        ("GET", format!("/v1/users/{USER}/devices/../status_board")),
        ("PUT", format!("/v1/users/{USER}/records/notebook")),
        ("GET", format!("/v1/users/{USER}/records/assistant")),
        ("PUT", format!("/v1/users/{USER}/records/approvalKeys")),
        ("GET", format!("/v1/users/{USER}/records/notebook?known=1")),
        ("GET", format!("/v1/users/{USER}/records/notebook/x")),
        ("GET", format!("/v1/users/{USER}/records")),
        ("GET", format!("/v1/users/{USER}/presences")),
    ] {
        assert!(
            b.sign_request(refused.0, &refused.1, NOW).is_err(),
            "{refused:?}"
        );
    }
    assert!(b.sign_request("GET", &ok[0], 0).is_err());
    assert!(b.sign_request("GET", &ok[0], -5).is_err());
    // A clock stepped back more than a second is taken again.
    let r = b.sign_request("GET", &ok[0], NOW - 60_000).unwrap();
    assert_eq!(
        r["headers"]["X-Krowk-Timestamp"],
        (NOW - 60_000).to_string().as_str()
    );
}

/// A command is built from typed fields, with the person as its origin, and
/// opens at the host exactly as sent: its id, both devices and the
/// generation bound; its body the registry's; its POST signed.
pub fn host_commands_are_built_sealed_and_signed_here<A: Api>() {
    let mut w = World::new();
    let (mut b, _, id) = paired::<A>(&mut w);
    let host = w.host.id();
    let me = DeviceId::parse(&id).unwrap();
    let option = json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"option": "b"}});
    let cases = [
        json!({"type": "ping"}),
        json!({"type": "ping", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f"}),
        json!({"type": "lists", "project": "github.com/acme/app"}),
        option.clone(),
        json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"text": "ship it"}}),
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "ship it after the tests pass"}),
        json!({"type": "interrupt", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f"}),
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "from the phone", "via": "telegram"}),
        json!({"type": "read", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f"}),
        json!({"type": "read", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "page": "p2"}),
        json!({"type": "ring", "nonce": "00112233445566778899aabbccddeeff"}),
        // The Mini App's Gruntas tab's (Telegram spec D9, D10).
        json!({"type": "assistantRequest", "text": "rerun the storefront's tests"}),
        json!({"type": "ledger", "page": "20"}),
        json!({"type": "lower", "setting": "remote", "value": "steer"}),
    ];
    let mut seen = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let post = b
            .seal_host_command(USER, &host.to_string(), c.clone(), NOW + 10 * i as i64)
            .unwrap();
        let cid = post["commandId"].as_str().unwrap().to_string();
        assert!(
            host_command::session_id_shaped(&cid)
                && cid == cid.to_lowercase()
                && cid.as_bytes()[14] == b'4',
            "a random version 4 UUID: {cid}"
        );
        assert!(!seen.contains(&cid));
        seen.push(cid.clone());
        let r = &post["request"];
        let target = format!("/v1/users/{USER}/devices/{host}/commands");
        assert_eq!(
            (r["method"].as_str().unwrap(), r["target"].as_str().unwrap()),
            ("POST", target.as_str())
        );
        let body = r["body"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(body).unwrap();
        assert_eq!(parsed["command"]["id"], cid.as_str());
        let sealed = e2e::unhex(parsed["command"]["sealed"].as_str().unwrap()).unwrap();
        // The signature covers the body as sent.
        let signing = w
            .chain
            .devices()
            .iter()
            .find(|d| d.id() == me)
            .unwrap()
            .signing;
        let at = r["headers"]["X-Krowk-Timestamp"].as_str().unwrap();
        let digest = {
            use sha2::{Digest as _, Sha256};
            e2e::hex(&Sha256::digest(body.as_bytes()))
        };
        let lines = format!("krowk/registry/v2\nPOST\n{target}\n{at}\n{digest}\n{id}\n{ORIGIN}");
        assert!(e2e::verify_registry_request(
            &signing.0,
            &e2e::unhex(r["headers"]["X-Krowk-Signature"].as_str().unwrap()).unwrap(),
            lines.as_bytes()
        ));
        // At the host: bound to this id and these two devices, sealed to the person.
        let json = e2e::open_from_person(
            &sealed,
            Label::HostCommand,
            &host_command::binding(&cid, &me, &host),
            &w.keys,
        )
        .unwrap();
        let c: Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(c["type"], cases[i]["type"]);
        if let Some(origin) = c.get("origin") {
            assert_eq!(origin["kind"], "person");
            assert_eq!(origin["device"], "Firefox");
            assert!(origin.get("sessionId").is_none(), "{origin}");
            // The channel is a label the sender names (the Telegram spec, D10).
            assert_eq!(origin.get("via"), cases[i].get("via"), "{origin}");
        } else {
            assert!(matches!(
                cases[i]["type"].as_str().unwrap(),
                "ping" | "lists" | "read" | "ring" | "ledger" | "lower"
            ));
        }
        if cases[i]["type"] != "decide" {
            // What the host reads is what was asked, field for field.
            let mut asked = cases[i].clone();
            asked.as_object_mut().unwrap().remove("via");
            for (k, v) in asked.as_object().unwrap() {
                assert_eq!(&c[k], v, "{k} of {c}");
            }
        }
        assert!(
            e2e::open_from_person(
                &sealed,
                Label::HostCommand,
                &host_command::binding(&cid, &host, &me),
                &w.keys
            )
            .is_err(),
            "not bound the other way round"
        );
    }
    assert_eq!(seen.len(), 14);
    // What a command may not be.
    let mut bad = |c: Value| assert!(b_err(&mut b, &host.to_string(), c.clone()).is_some(), "{c}");
    bad(
        json!({"type": "start", "cwd": "/", "model": {"instance": "a", "model": "b"}, "prompt": "x"}),
    );
    bad(json!({"type": "run"}));
    bad(json!({"type": "message", "session": "../x", "text": "hi"}));
    bad(
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "  "}),
    );
    bad(
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "x".repeat(9000)}),
    );
    bad(
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "hi", "origin": {"kind": "agent"}}),
    );
    bad(
        json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"option": "z"}}),
    );
    bad(
        json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"text": "  "}}),
    );
    bad(json!({"type": "decide", "decision": "nope", "choice": {"option": "a"}}));
    bad(
        json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"option": "a"}, "origin": {"kind": "agent", "sessionId": "x"}}),
    );
    bad(json!({"type": "interrupt"}));
    bad(json!({"type": "assistantRequest", "text": " "}));
    bad(json!({"type": "assistantRequest", "text": "x".repeat(9000)}));
    bad(json!({"type": "assistantRequest", "text": "hi", "origin": {"kind": "agent"}}));
    bad(json!({"type": "ledger", "page": "a\u{7}"}));
    bad(json!({"type": "lower", "setting": "remote", "value": "max"}));
    bad(json!({"type": "lower", "setting": "account", "value": "off"}));
    bad(json!({"type": "ping", "session": ""}));
    bad(
        json!({"type": "message", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "text": "hi", "via": ""}),
    );
    bad(
        json!({"type": "interrupt", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "via": "tele\u{202e}gram"}),
    );
    bad(
        json!({"type": "decide", "decision": "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b", "choice": {"option": "a"}, "via": "x".repeat(65)}),
    );
    bad(json!({"type": "read", "session": "../x"}));
    bad(json!({"type": "read", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "page": ""}));
    bad(
        json!({"type": "read", "session": "0f0f0f0f-0f0f-4f0f-8f0f-0f0f0f0f0f0f", "via": "telegram"}),
    );
    bad(json!({"type": "ring", "nonce": "00112233445566778899AABBCCDDEEFF"}));
    bad(json!({"type": "ring", "nonce": "0011"}));
    bad(json!({"type": "changes", "since": "2026-01-01T00:00:00Z"}));
    bad(json!({"nothing": 1}));
    // Where it may go: a machine on the list, and no one else.
    for to in [
        me.to_string(),
        w.kit.id().to_string(),
        "00112233445566778899aabbccddeeff".to_string(),
        "nope".to_string(),
    ] {
        assert!(
            b.seal_host_command(USER, &to, json!({"type": "ping"}), NOW)
                .is_err(),
            "{to}"
        );
    }
    assert!(
        b.seal_host_command("../x", &host.to_string(), json!({"type": "ping"}), NOW)
            .is_err()
    );
    assert!(
        b.seal_host_command(
            USER,
            &w.second.id().to_string(),
            json!({"type": "ping"}),
            NOW
        )
        .is_ok()
    );
}

fn b_err<A: Api>(b: &mut A, to: &str, c: Value) -> Option<String> {
    b.seal_host_command(USER, to, c, NOW).err()
}

/// A rotation: the list a machine extends with a removal is taken up, the
/// browser then waits for its wrap of the new generation, adopts it only as
/// the list commits to it, and opens what is sealed under it.
pub fn a_rotation_is_taken_up_only_as_the_list_commits_to_it<A: Api>() {
    let mut w = World::new();
    let (mut b, mut kept, id) = paired::<A>(&mut w);
    let me = DeviceId::parse(&id).unwrap();
    let before = w.entries.clone();
    let second = w.second.subject();
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(second)],
            w.host.id(),
            &w.host.signing,
            T + 5,
        )
        .unwrap();
    assert_eq!(next.generation(), 2);
    let all = [w.entries.clone(), batch.entries.clone()].concat();

    // A shorter list is an older one, a forked one another's: refused.
    assert!(
        b.adopt_device_list(&before[..before.len() - 1]).is_err(),
        "shorter than the kept head"
    );
    let state = b.adopt_device_list(&all).unwrap();
    assert_eq!(
        (
            state["heldGeneration"].as_u64(),
            state["listGeneration"].as_u64()
        ),
        (Some(1), Some(2))
    );
    let host = w.host.id();
    let sealed_new = presence::seal(
        &w.announcement(),
        &UserKeys::new(batch.newest.clone(), batch.links.clone()).unwrap(),
        2,
        &host,
    )
    .unwrap();
    // Behind: nothing opens or is sealed until the new generation is taken up.
    assert!(
        b.open_presence(&host.to_string(), &sealed_new)
            .unwrap_err()
            .contains("user_key_behind")
    );
    assert!(
        b.seal_host_command(USER, &host.to_string(), json!({"type": "ping"}), NOW)
            .is_err()
    );
    let wrap = &batch.wraps.iter().find(|(d, _)| *d == me).unwrap().1;
    let links: Vec<String> = batch.links.iter().map(|l| e2e::hex(l)).collect();
    // Another device's wrap, a wrong generation and a forged link are refused.
    let other = &batch.wraps.iter().find(|(d, _)| *d == host).unwrap().1;
    assert!(
        b.adopt_key_generation(
            json!({"generation": 2, "wrappedKey": e2e::hex(other), "links": links})
        )
        .is_err()
    );
    assert!(
        b.adopt_key_generation(
            json!({"generation": 3, "wrappedKey": e2e::hex(wrap), "links": links})
        )
        .is_err()
    );
    assert!(
        b.adopt_key_generation(json!({"generation": 2, "wrappedKey": e2e::hex(wrap), "links": []}))
            .is_err(),
        "it must lead back down to the key held"
    );
    let state = b
        .adopt_key_generation(
            json!({"generation": 2, "wrappedKey": e2e::hex(wrap), "links": links}),
        )
        .unwrap();
    assert_eq!(
        (
            state["heldGeneration"].as_u64(),
            state["listGeneration"].as_u64()
        ),
        (Some(2), Some(2))
    );
    assert_eq!(
        b.open_presence(&host.to_string(), &sealed_new).unwrap()["name"],
        "studio"
    );
    assert!(
        b.seal_host_command(USER, &host.to_string(), json!({"type": "ping"}), NOW)
            .is_ok()
    );
    // The writes are the keystore's, and a restart holds the new generation.
    kept.keep(b.take_writes());
    let mut restarted: A = kept.load();
    assert_eq!(restarted.state().unwrap()["heldGeneration"], 2);
    assert_eq!(
        restarted
            .open_presence(&host.to_string(), &sealed_new)
            .unwrap()["name"],
        "studio"
    );
    // Taking it up again is refused: this browser holds it.
    assert!(
        b.adopt_key_generation(
            json!({"generation": 2, "wrappedKey": e2e::hex(wrap), "links": links})
        )
        .is_err()
    );
}

/// A list this browser is no longer on is refused, with the reason.
pub fn a_removed_browser_is_told_so<A: Api>() {
    let mut w = World::new();
    let (mut b, _, id) = paired::<A>(&mut w);
    let me = DeviceId::parse(&id).unwrap();
    let (_, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(Subject::of(
                w.chain.devices().iter().find(|d| d.id() == me).unwrap(),
            ))],
            w.host.id(),
            &w.host.signing,
            T + 5,
        )
        .unwrap();
    let all = [w.entries.clone(), batch.entries].concat();
    assert!(
        b.adopt_device_list(&all)
            .unwrap_err()
            .contains("device_removed")
    );
}

/// A reply that checks in no way it must: another device's wrap, a signer
/// that is not A, a generation that is not the list's, a browser added as a
/// machine. Each is refused, keeps nothing, earns no ack, and cannot be
/// tried again (the pairing is over).
pub fn a_reply_that_does_not_check_is_refused_and_kept_nowhere<A: Api>() {
    fn attempt<A: Api>(
        because: &str,
        tamper: impl Fn(&World, &NewDevice) -> gruntas_core::Zeroizing<Vec<u8>>,
    ) {
        let w = World::new();
        let mut b = A::new(ORIGIN).unwrap();
        let a = PairA::new(PeerKind::SamePersonDevice, USER, w.host.id()).unwrap();
        let code = a.code().to_string();
        let hello = b
            .pair_start("Firefox", "linux", USER, &host_of(&w), &code)
            .unwrap();
        let (await_confirm, spake) = a.receive_hello(&hello).unwrap();
        let confirmed = await_confirm
            .receive_confirm(&b.pair_receive_spake(&spake).unwrap())
            .unwrap();
        let payload = tamper(&w, confirmed.device());
        let (_, reply) = confirmed.approve(&payload).unwrap();
        let why = b.pair_receive_reply(&reply).unwrap_err();
        assert!(why.contains(because), "{why}");
        assert!(
            b.pair_receive_reply(&reply).is_err(),
            "the pairing is over, so a retry has none to reach"
        );
        assert!(b.pair_acknowledge().is_err());
        let mut kept = Kept::default();
        kept.keep(b.take_writes());
        assert!(
            !kept
                .0
                .iter()
                .any(|(s, _)| s == "user-keys" || s == "device-list")
        );
        assert_eq!(b.state().unwrap()["paired"], false);
    }
    fn add(
        w: &World,
        new: &NewDevice,
        kind: Kind,
        signer: &Dev,
    ) -> (Vec<SignedEntry>, u32, Vec<u8>) {
        let subject = Subject {
            kind,
            name: new.name.clone(),
            os: new.os.clone(),
            device: new.device,
            signing: new.signing,
        };
        let (next, batch) = w
            .chain
            .batch(
                w.keys.newest(),
                vec![Change::Add(subject)],
                signer.id(),
                &signer.signing,
                T + 1,
            )
            .unwrap();
        let wrap = batch
            .wraps
            .iter()
            .find(|(d, _)| *d == new.id())
            .unwrap()
            .1
            .clone();
        (
            [w.entries.clone(), batch.entries].concat(),
            next.generation(),
            wrap,
        )
    }
    attempt::<A>("does not add exactly this device", |w, new| {
        let (all, generation, wrap) = add(w, new, Kind::Device, &w.host);
        pairing_payload::seal(
            &all,
            &w.keys,
            generation,
            &wrap,
            &w.host.signing.public(),
            None,
            false,
            &[],
        )
    });
    attempt::<A>("does not add exactly this device", |w, new| {
        let (all, generation, wrap) = add(w, new, Kind::Browser, &w.second);
        pairing_payload::seal(
            &all,
            &w.keys,
            generation,
            &wrap,
            &w.host.signing.public(),
            None,
            false,
            &[],
        )
    });
    attempt::<A>("not the generation", |w, new| {
        let (all, generation, wrap) = add(w, new, Kind::Browser, &w.host);
        pairing_payload::seal(
            &all,
            &w.keys,
            generation + 1,
            &wrap,
            &w.host.signing.public(),
            None,
            false,
            &[],
        )
    });
    attempt::<A>("wrapped for another device", |w, new| {
        let (all, generation, _) = add(w, new, Kind::Browser, &w.host);
        let to_host = w.keys.newest().wrap_to(&w.host.key.public()).unwrap();
        pairing_payload::seal(
            &all,
            &w.keys,
            generation,
            &to_host,
            &w.host.signing.public(),
            None,
            false,
            &[],
        )
    });
    attempt::<A>("not on the chain with the signing key it sent", |w, new| {
        let (all, generation, wrap) = add(w, new, Kind::Browser, &w.host);
        pairing_payload::seal(
            &all,
            &w.keys,
            generation,
            &wrap,
            &w.second.signing.public(),
            None,
            false,
            &[],
        )
    });
}

/// B's reply in hand, a valid one: the pairing driven to just before
/// `pair_receive_reply` against `w`.
fn reach_reply<A: Api>(w: &World, b: &mut A) -> Vec<u8> {
    let a = PairA::new(PeerKind::SamePersonDevice, USER, w.host.id()).unwrap();
    let code = a.code().to_string();
    let hello = b
        .pair_start("Firefox", "linux", USER, &host_of(w), &code)
        .unwrap();
    let (await_confirm, spake) = a.receive_hello(&hello).unwrap();
    let confirmed = await_confirm
        .receive_confirm(&b.pair_receive_spake(&spake).unwrap())
        .unwrap();
    let new = confirmed.device().clone();
    let subject = Subject {
        kind: Kind::Browser,
        name: new.name.clone(),
        os: new.os.clone(),
        device: new.device,
        signing: new.signing,
    };
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Add(subject)],
            w.host.id(),
            &w.host.signing,
            T + 1,
        )
        .unwrap();
    let wrap = &batch.wraps.iter().find(|(d, _)| *d == new.id()).unwrap().1;
    let all = [w.entries.clone(), batch.entries].concat();
    let payload = pairing_payload::seal(
        &all,
        &w.keys,
        next.generation(),
        wrap,
        &w.host.signing.public(),
        None,
        false,
        &[],
    );
    confirmed.approve(&payload).unwrap().1
}

/// Nothing may change under a pairing: slots loaded between its start and
/// the reply end it, a cancel or a lock after the reply forgets what it kept,
/// and an ack waits for the writes, once.
pub fn a_pairing_is_ended_by_what_changes_under_it<A: Api>() {
    // Another browser's slots, valid ones, to load where they do not belong.
    let (_, other, _) = paired::<A>(&mut World::new());
    let slot = |name: &str| other.0.iter().find(|(s, _)| s == name).unwrap().1.clone();
    for (loaded, because) in [
        ("user-keys", "holds keys already"),
        ("device-list", "holds keys already"),
        ("signing", "keys changed"),
        ("device", "keys changed"),
    ] {
        let w = World::new();
        let mut b = A::new(ORIGIN).unwrap();
        let reply = reach_reply(&w, &mut b);
        b.load_slot(loaded, &slot(loaded)).unwrap();
        let why = b.pair_receive_reply(&reply).unwrap_err();
        assert!(why.contains(because), "{loaded}: {why}");
        assert!(b.pair_acknowledge().is_err());
        let mut kept = Kept::default();
        kept.keep(b.take_writes());
        assert!(
            !kept
                .0
                .iter()
                .any(|(s, _)| s == "user-keys" || s == "device-list"),
            "{loaded}: the reply kept nothing"
        );
    }
    // Cancelled after the reply: forgotten again, and the removals are to be taken.
    let w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    let reply = reach_reply(&w, &mut b);
    b.pair_receive_reply(&reply).unwrap();
    b.pair_cancel();
    assert!(
        b.pair_acknowledge().is_err(),
        "a cancelled pairing has no ack"
    );
    let mut kept = Kept::default();
    kept.keep(b.take_writes());
    assert!(
        !kept
            .0
            .iter()
            .any(|(s, _)| s == "user-keys" || s == "device-list")
    );
    assert_eq!(b.state().unwrap()["paired"], false);
    // Locked after the reply: the pending ack goes with the keys.
    let mut b = A::new(ORIGIN).unwrap();
    let reply = reach_reply(&w, &mut b);
    b.pair_receive_reply(&reply).unwrap();
    b.take_writes();
    b.lock();
    assert!(b.pair_acknowledge().is_err());
}

/// TG03 (Telegram spec, D10): the module approves each step-up act as the
/// core's shared vectors say (gruntas-core's tests/fixtures/
/// approval_vectors.json), with no keys held, and refuses a seed that is
/// not 32 bytes and an act that is not well formed.
pub fn approves_as_the_shared_vectors_say<A: Api>() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../gruntas-core/tests/fixtures/approval_vectors.json"
    ))
    .unwrap();
    let seed = e2e::unhex(v["seed"].as_str().unwrap()).unwrap();
    let mut b = A::new(ORIGIN).unwrap();
    for c in v["vectors"].as_array().unwrap() {
        let a = b
            .approve(&seed, c["act"].clone(), c["epoch"].as_u64().unwrap())
            .unwrap();
        assert_eq!(
            a,
            json!({ "key": v["key"], "signature": c["signature"] }),
            "{}",
            c["act"]
        );
    }
    assert!(
        b.approve(
            &seed[..31],
            json!({ "type": "resume", "day": "2026-12-02" }),
            1
        )
        .is_err()
    );
    assert!(
        b.approve(&seed, json!({ "type": "resume", "day": "tomorrow" }), 1)
            .is_err()
    );
}

/// TG05 (Telegram spec, D12): the module hashes a permission prompt's input
/// as the core's shared vectors say (gruntas-core's tests/fixtures/
/// permission_vectors.json), with no keys held.
pub fn hashes_a_permission_input_as_the_shared_vectors_say<A: Api>() {
    let v: Value = serde_json::from_str(include_str!(
        "../../../gruntas-core/tests/fixtures/permission_vectors.json"
    ))
    .unwrap();
    let b = A::new(ORIGIN).unwrap();
    for c in v["vectors"].as_array().unwrap() {
        let hash = b
            .permission_input_hash(
                c["session"].as_str().unwrap(),
                c["tool"].as_str().unwrap(),
                c["input"].clone(),
            )
            .unwrap();
        assert_eq!(hash, c["hash"].as_str().unwrap(), "{}", c["tool"]);
    }
}

/// TG03 (D10): a paired browser publishes its approval key signed by its
/// own device key, which a machine takes from the person's record; an
/// unpaired one publishes nothing.
pub fn publishes_its_approval_key_signed_by_its_device<A: Api>() {
    use gruntas_core::approval::{ApprovalKey, ApprovalKeys, PublishedKey};
    let mut w = World::new();
    let (mut b, _, _) = paired::<A>(&mut w);
    let seed = [4u8; 32];
    let out = b.publish_approval_key(USER, &seed).unwrap();
    let key = ApprovalKey::from_seed(&seed).unwrap();
    assert_eq!(out["fingerprint"], key.fingerprint());
    let published: PublishedKey = serde_json::from_value(out["published"].clone()).unwrap();
    let listed = ApprovalKeys {
        keys: vec![published],
    }
    .listed(USER, &w.chain);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].fingerprint, key.fingerprint());
    assert!(
        ApprovalKeys {
            keys: vec![serde_json::from_value(out["published"].clone()).unwrap()]
        }
        .listed("someone-else", &w.chain)
        .is_empty()
    );
    assert!(
        A::new(ORIGIN)
            .unwrap()
            .publish_approval_key(USER, &seed)
            .is_err(),
        "unpaired"
    );
}

/// TG10 (D10): the desktop's approval key, put into the person's
/// `approvalKeys` record one revision up, beside the keys already there,
/// in place of its own earlier one; a machine lists it under the browser's
/// signature. A record the registry gives under another revision is refused.
pub fn puts_its_approval_key_into_the_persons_record<A: Api>() {
    use gruntas_core::approval::{ApprovalKey, ApprovalKeys, PublishedKey};
    use gruntas_core::assistant::{OpenRecord, open_record};
    let mut w = World::new();
    let (mut b, _, me) = paired::<A>(&mut w);
    let at = OpenRecord {
        person: USER,
        keys: &w.keys,
        chain: &w.chain,
        seen: None,
        pins: &[],
        epoch: 0,
        attributed: false,
        floors: gruntas_core::assistant::attributed::Floors::NONE,
    };
    let sealed_of = |put: &Value| {
        let body: Value = serde_json::from_str(put["request"]["body"].as_str().unwrap()).unwrap();
        e2e::unhex(body["record"]["sealed"].as_str().unwrap()).unwrap()
    };
    let first = b.approval_key_put(USER, &[4u8; 32], None).unwrap();
    assert_eq!(
        (first["revision"].as_u64(), first["replaces"].as_u64()),
        (Some(1), Some(0))
    );
    assert_eq!(first["request"]["method"], "PUT");
    assert_eq!(
        first["request"]["target"],
        format!("/v1/users/{USER}/records/approvalKeys")
    );
    assert_eq!(
        first["fingerprint"],
        ApprovalKey::from_seed(&[4u8; 32]).unwrap().fingerprint()
    );
    let record = sealed_of(&first);
    let opened = open_record::<ApprovalKeys>(&record, &at).unwrap();
    let listed = opened.record.listed(USER, &w.chain);
    assert_eq!(
        (
            listed.len(),
            listed[0].device.to_string(),
            &listed[0].fingerprint
        ),
        (
            1,
            me.clone(),
            &first["fingerprint"].as_str().unwrap().to_string()
        )
    );
    // Again, with a new key, over a record that also holds a device this browser's list doesn't
    // know yet (a phone paired a moment ago): one key for this device, the other kept, at revision 2.
    let mut held = opened.record.clone();
    held.keys.push(PublishedKey {
        device: "00112233445566778899aabbccddeeff".into(),
        key: "ab".repeat(32),
        signature: "cd".repeat(64),
    });
    let record = gruntas_core::assistant::seal_record(
        &held,
        USER,
        1,
        &w.host.id(),
        &w.host.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    let second = b
        .approval_key_put(USER, &[5u8; 32], Some((&record, 1)))
        .unwrap();
    assert_eq!(
        (second["revision"].as_u64(), second["replaces"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(
        (first["unchanged"].as_bool(), second["unchanged"].as_bool()),
        (Some(false), Some(false)),
        "a key not there yet, or another key, changes the record"
    );
    let again = b
        .approval_key_put(USER, &[5u8; 32], Some((&sealed_of(&second), 2)))
        .unwrap();
    assert_eq!(
        again["unchanged"], true,
        "the same key put again changes nothing"
    );
    let written = open_record::<ApprovalKeys>(&sealed_of(&second), &at)
        .unwrap()
        .record;
    assert_eq!(
        written
            .keys
            .iter()
            .map(|k| k.device.clone())
            .collect::<Vec<_>>(),
        vec!["00112233445566778899aabbccddeeff".to_string(), me.clone()]
    );
    let listed = written.listed(USER, &w.chain);
    assert_eq!(
        listed
            .iter()
            .map(|l| l.fingerprint.clone())
            .collect::<Vec<_>>(),
        vec![ApprovalKey::from_seed(&[5u8; 32]).unwrap().fingerprint()]
    );
    assert!(
        b.approval_key_put(USER, &[5u8; 32], Some((&record, 2)))
            .is_err(),
        "held to the revision the registry gave"
    );
    assert!(
        b.approval_key_put(USER, &[5u8; 32], Some((b"not sealed", 1)))
            .is_err()
    );
    assert!(b.approval_key_put("../x", &[5u8; 32], None).is_err());
    assert!(
        A::new(ORIGIN)
            .unwrap()
            .approval_key_put(USER, &[5u8; 32], None)
            .is_err(),
        "unpaired"
    );
}

/// TG04 (Telegram spec D14): a paired browser writes the attributed
/// assistant record a machine wrote: a rule accepted with its approval,
/// which counts on a machine that pinned the key and nowhere else; focus
/// with no seed; a step-up write with no seed refused; and no record of
/// this release's format yet refused. Each write replaces exactly the
/// revision it read, signed as the PUT.
pub fn writes_the_assistant_record_with_attribution<A: Api>() {
    use gruntas_core::approval::{ApprovalKey, Pin};
    use gruntas_core::assistant::attributed::{self, AttributedRecord};
    use gruntas_core::assistant::{
        AssistantRecord, Designation, OpenRecord, open_record, seal_record,
    };
    let mut w = World::new();
    let (mut b, _, me) = paired::<A>(&mut w);
    let host = w.host.id();
    let on = AssistantRecord {
        epoch: 1,
        designation: Some(Designation {
            device: host.to_string(),
            account: "claude:work".into(),
            harness: None,
            epoch: 1,
            previous: None,
            reach: vec![host.to_string()],
            lease_start: "2026-09-21T00:00:00Z".into(),
            brief: "08:30".into(),
        }),
        ..AssistantRecord::default()
    };
    let written = attributed::attribute(
        None,
        &AssistantRecord::default(),
        &on,
        USER,
        &host,
        &w.host.signing,
    )
    .unwrap();
    let sealed = seal_record(
        &written,
        USER,
        1,
        &host,
        &w.host.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    let rule = json!({ "id": "r1", "project": "github.com/acme/app", "kind": "merge-order", "labels": ["merge", "wait"], "answer": "merge", "statement": "Merge when green.", "acceptedAt": "2026-09-21T09:00:00Z" });
    let seed = [9u8; 32];
    let put = b
        .record_write(
            USER,
            Some(&sealed),
            1,
            json!({ "type": "acceptRule", "rule": rule }),
            &seed,
            NOW,
        )
        .unwrap();
    assert_eq!(
        (put["revision"].as_u64(), put["replaces"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(put["request"]["method"], "PUT");
    assert_eq!(
        put["request"]["target"],
        format!("/v1/users/{USER}/records/assistantV2")
    );
    let body: Value = serde_json::from_str(put["request"]["body"].as_str().unwrap()).unwrap();
    assert_eq!(
        (
            body["record"]["revision"].as_u64(),
            body["record"]["replaces"].as_u64()
        ),
        (Some(2), Some(1))
    );
    let next = e2e::unhex(body["record"]["sealed"].as_str().unwrap()).unwrap();
    let at = OpenRecord {
        person: USER,
        keys: &w.keys,
        chain: &w.chain,
        seen: None,
        pins: &[],
        epoch: 0,
        attributed: false,
        floors: gruntas_core::assistant::attributed::Floors::NONE,
    };
    let opened = open_record::<AttributedRecord>(&next, &at).unwrap();
    assert_eq!(opened.signer.to_string(), me);
    let pins = [Pin {
        device: me.clone(),
        fingerprint: ApprovalKey::from_seed(&seed).unwrap().fingerprint(),
    }];
    assert_eq!(
        opened
            .record
            .counted(
                USER,
                &w.chain,
                &pins,
                gruntas_core::assistant::attributed::Floors::NONE
            )
            .unwrap()
            .rules
            .len(),
        1,
        "counted where the key is pinned"
    );
    assert!(
        opened
            .record
            .counted(
                USER,
                &w.chain,
                &[],
                gruntas_core::assistant::attributed::Floors::NONE
            )
            .unwrap()
            .rules
            .is_empty(),
        "and nowhere else"
    );

    let focus = b
        .record_write(
            USER,
            Some(&next),
            2,
            json!({ "type": "focus", "focus": "billing" }),
            &[],
            NOW,
        )
        .unwrap();
    assert_eq!(focus["replaces"].as_u64(), Some(2));
    assert!(
        b.record_write(
            USER,
            Some(&next),
            2,
            json!({ "type": "renewLease" }),
            &[],
            NOW
        )
        .unwrap_err()
        .contains("approval key")
    );
    assert!(
        b.record_write(USER, None, 0, json!({ "type": "off" }), &[], NOW)
            .unwrap_err()
            .contains("this release's format")
    );
    assert!(
        b.record_write(
            USER,
            Some(&next),
            2,
            json!({ "type": "designate" }),
            &[],
            NOW
        )
        .is_err(),
        "no write names the designation"
    );
}

/// The inbox's view of the assistant (the Telegram spec, D9, D10): the
/// record's epoch and the notebook's recommendations, each opened as a
/// machine opens it. A notebook its writer may not have written, or that
/// does not open, gives none; no record is epoch 0.
pub fn opens_the_assistants_epoch_and_recommendations<A: Api>() {
    use gruntas_core::assistant::attributed;
    use gruntas_core::assistant::{
        AssistantRecord, Designation, Notebook, StoredRecommendation, seal_record,
    };
    let mut w = World::new();
    let (mut b, _, _) = paired::<A>(&mut w);
    let host = w.host.id();
    let none = b.open_assistant(USER, None, None).unwrap();
    assert_eq!(
        (&none["epoch"], &none["recommendations"]),
        (&json!(0), &json!([]))
    );
    let on = AssistantRecord {
        epoch: 3,
        designation: Some(Designation {
            device: host.to_string(),
            account: "claude:work".into(),
            harness: None,
            epoch: 3,
            previous: None,
            reach: vec![host.to_string()],
            lease_start: "2026-09-21T00:00:00Z".into(),
            brief: "08:30".into(),
        }),
        ..AssistantRecord::default()
    };
    let written = attributed::attribute(
        None,
        &AssistantRecord::default(),
        &on,
        USER,
        &host,
        &w.host.signing,
    )
    .unwrap();
    let record = seal_record(
        &written,
        USER,
        4,
        &host,
        &w.host.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    let rec = StoredRecommendation {
        machine: host.to_string(),
        decision: "5b1c7f9e-2a4d-4e6f-8a1b-3c5d7e9f1a2b".into(),
        option: "b".into(),
        why: "The tests pass on b.".into(),
        evidence: vec![],
    };
    let notebook = Notebook {
        epoch: 3,
        recommendations: vec![rec],
        ..Notebook::default()
    };
    let sealed = seal_record(
        &notebook,
        USER,
        7,
        &host,
        &w.host.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    let view = b
        .open_assistant(USER, Some((&record, 4)), Some((&sealed, 7)))
        .unwrap();
    assert_eq!(view["epoch"], 3);
    assert_eq!(view["recommendations"][0]["option"], "b");
    assert_eq!(view["recommendations"][0]["why"], "The tests pass on b.");
    // Held to the revision the registry gave it.
    assert!(b.open_assistant(USER, Some((&record, 5)), None).is_err());
    assert_eq!(
        b.open_assistant(USER, Some((&record, 4)), Some((&sealed, 8)))
            .unwrap()["recommendations"],
        json!([])
    );
    // Written by another than the designated device, or under another epoch: none.
    let other = seal_record(
        &notebook,
        USER,
        7,
        &w.second.id(),
        &w.second.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    assert_eq!(
        b.open_assistant(USER, Some((&record, 4)), Some((&other, 7)))
            .unwrap()["recommendations"],
        json!([])
    );
    let stale = seal_record(
        &Notebook {
            epoch: 2,
            ..notebook.clone()
        },
        USER,
        7,
        &host,
        &w.host.signing,
        &w.keys,
        w.chain.generation(),
    )
    .unwrap();
    assert_eq!(
        b.open_assistant(USER, Some((&record, 4)), Some((&stale, 7)))
            .unwrap()["recommendations"],
        json!([])
    );
    assert!(b.open_assistant("../x", None, None).is_err());
}

// ------------------------------------------------------- the machine names

/// The shared vectors' machines, as one person's device list, and the
/// vectors with their device ids put in place of the vectors' (`aaaa…` is
/// the first machine, `bbbb…` the second, and so on) in the record and in
/// each change; a device the vectors name that no machine is stays.
fn names_world() -> (World, Vec<String>, Value) {
    let mut v: Value = serde_json::from_str(include_str!(
        "../../../gruntas-core/tests/fixtures/machine_names_vectors.json"
    ))
    .unwrap();
    let chain_names: Vec<&'static str> = v["machines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &*m["chainName"].as_str().unwrap().to_string().leak())
        .collect();
    let (w, more) = World::named(chain_names[0], chain_names[1], &chain_names[2..]);
    let ids: Vec<String> = [w.host.id(), w.second.id()]
        .into_iter()
        .chain(more.iter().map(Dev::id))
        .map(|d| d.to_string())
        .collect();
    let ours: Vec<(String, String)> = v["machines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["device"].as_str().unwrap().to_string())
        .zip(ids.clone())
        .collect();
    let id_of = |d: &str| {
        ours.iter()
            .find(|(theirs, _)| theirs == d)
            .map_or(d.to_string(), |(_, id)| id.clone())
    };
    let record = v["record"]["machines"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(d, e)| (id_of(d), e.clone()))
        .collect::<serde_json::Map<_, _>>();
    v["record"]["machines"] = Value::Object(record);
    for case in v["changes"].as_array_mut().unwrap() {
        case["device"] = json!(id_of(case["device"].as_str().unwrap()));
    }
    for m in v["machines"].as_array_mut().unwrap() {
        m["device"] = json!(id_of(m["device"].as_str().unwrap()));
    }
    (w, ids, v)
}

fn names_writer(w: &World) -> gruntas_core::store::Writer<'_> {
    gruntas_core::store::Writer {
        device: w.host.id(),
        signing: &w.host.signing,
        keys: &w.keys,
        current_generation: w.chain.generation(),
    }
}

/// The names record a signed PUT carries, as the body says, at its revision.
fn names_put(put: &Value) -> (Vec<u8>, u64, u64) {
    let body: Value = serde_json::from_str(put["request"]["body"].as_str().unwrap()).unwrap();
    (
        e2e::unhex(body["record"]["sealed"].as_str().unwrap()).unwrap(),
        body["record"]["revision"].as_u64().unwrap(),
        body["record"]["replaces"].as_u64().unwrap(),
    )
}

fn ms_of(rfc3339: &str) -> i64 {
    rfc3339.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

/// MN05 (R-NAME-2, R-NAME-10): every change of the shared vectors, made by
/// a browser on the vectors' record, refuses with the CLI's code and words,
/// or says what the CLI says, its ring naming a browser; and the record it
/// signs opens on a machine, verified, held to the pin of the one it
/// replaces, with the names the CLI's change gives and the browser as who
/// made it.
pub fn mn05_a_browser_writes_and_refuses_as_the_shared_vectors_say<A: Api>() {
    use gruntas_core::machine_names::{self as names, ChangedBy, Names};
    use gruntas_core::store::{Pin, Reader};
    let (mut w, ids, v) = names_world();
    let record: Names = serde_json::from_value(v["record"].clone()).unwrap();
    let sealed = names::seal(&record, USER, 1, None, &names_writer(&w)).unwrap();
    let (mut b, _, me) = paired::<A>(&mut w);
    let tailscale: serde_json::Map<String, Value> = v["machines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| {
            Some((
                m["device"].as_str()?.to_string(),
                json!(format!("{}.tail8b1d70.ts.net", m["tailscale"].as_str()?)),
            ))
        })
        .collect();
    let now = ms_of(v["now"].as_str().unwrap());
    let view = b
        .names_open(
            USER,
            None,
            Some((&sealed, 1)),
            Value::Object(tailscale),
            now,
        )
        .unwrap();
    assert_eq!(
        (view["revision"].as_u64(), &view["refused"]),
        (Some(1), &Value::Null),
        "{view}"
    );
    assert_eq!(
        view["machines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["device"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ids,
        "the device list's machines, the browser and the kit left out"
    );
    assert_eq!(
        (
            &view["machines"][0]["name"],
            &view["machines"][0]["handle"],
            &view["machines"][0]["tailscale"]
        ),
        (
            &json!("Elvinas' Arch"),
            &json!("elvinas-arch"),
            &json!("primevise-arch")
        )
    );
    let r = Reader {
        keys: &w.keys,
        chain: &w.chain,
    };
    let mut signed = 0;
    for case in v["changes"].as_array().unwrap() {
        let (device, expect) = (case["device"].as_str().unwrap(), &case["expect"]);
        let out = b
            .names_write(USER, device, case["change"].clone(), now)
            .unwrap();
        if let Some(code) = expect["refused"].as_str() {
            assert_eq!(
                (
                    out["outcome"].as_str(),
                    out["code"].as_str(),
                    &out["message"]
                ),
                (Some("refused"), Some(code), &expect["message"]),
                "{case}"
            );
            continue;
        }
        // A change that changes nothing writes nothing, as the CLI's: the
        // vectors' after is the machine's names as the record holds them.
        if out["outcome"] == "unchanged" {
            assert_eq!(out["message"], expect["message"], "{case}");
            let held = &v["record"]["machines"][device];
            assert_eq!(
                (
                    &expect["after"]["aliases"],
                    expect["after"]["chosen"]
                        .as_bool()
                        .unwrap()
                        .then(|| &expect["after"]["name"])
                ),
                (&held["aliases"], held.get("name")),
                "{case}"
            );
            continue;
        }
        signed += 1;
        assert_eq!(
            (out["outcome"].as_str(), &out["message"]),
            (Some("signed"), &expect["message"]),
            "{case}"
        );
        assert_eq!(
            out["ring"].as_str().unwrap(),
            expect["ring"]
                .as_str()
                .unwrap()
                .replace("by you", "by a browser"),
            "{case}"
        );
        assert_eq!(
            (
                out["request"]["method"].as_str(),
                out["request"]["target"].as_str()
            ),
            (
                Some("PUT"),
                Some(format!("/v1/users/{USER}/records/machine_names").as_str())
            )
        );
        let (next, revision, replaces) = names_put(&out);
        assert_eq!(
            (
                revision,
                replaces,
                out["revision"].as_u64(),
                out["replaces"].as_u64()
            ),
            (2, 1, Some(2), Some(1))
        );
        let held = names::open(&next, 2, USER, Some(&Pin::of(1, &sealed)), &r)
            .unwrap_or_else(|e| panic!("a machine opens it: {e}; {case}"));
        assert_eq!(held.signer.to_string(), me);
        let entry = &held.names.machines[device];
        assert_eq!(
            entry.changed.as_ref().unwrap().by,
            ChangedBy::Browser { device: me.clone() }
        );
        assert_eq!(
            (json!(entry.name), json!(entry.aliases)),
            (
                if expect["after"]["chosen"].as_bool().unwrap() {
                    expect["after"]["name"].clone()
                } else {
                    Value::Null
                },
                expect["after"]["aliases"].clone()
            ),
            "{case}"
        );
    }
    assert!(
        signed >= 5,
        "the vectors' changes that go through were written"
    );
}

/// MN05 (R-NAME-1, R-NAME-3): the browser holds the record to the pin of
/// the one the key origin kept — a rollback, a fork or none served is
/// refused and the kept one shown — and a write the registry refused as a
/// conflict is made again once on the record read after it, its
/// collisions checked again; a second conflict is reported as the CLI
/// reports it.
pub fn mn05_the_record_is_held_to_its_pin_and_a_conflict_is_made_again_once<A: Api>() {
    use gruntas_core::machine_names::{self as names, Change, ChangedBy, Names};
    use gruntas_core::store::{Pin, Reader};
    let mut w = World::new();
    let (mut b, _, me) = paired::<A>(&mut w);
    let (host, second) = (w.host.id().to_string(), w.second.id().to_string());
    let none = json!({});
    let by = ChangedBy::Person {
        device: host.clone(),
    };
    let ms = [
        names::Machine {
            device: host.clone(),
            chain_name: "studio".into(),
            tailscale: None,
        },
        names::Machine {
            device: second.clone(),
            chain_name: "laptop".into(),
            tailscale: None,
        },
    ];
    let machine =
        |base: &Names, change: Change, on: &str, revision: u64, previous: Option<&[u8]>| {
            let mut n = base.clone();
            n.apply(
                on,
                &change,
                &by,
                jiff::Timestamp::from_millisecond(NOW).unwrap(),
                &ms,
            )
            .unwrap();
            (
                n.clone(),
                names::seal(
                    &n,
                    USER,
                    revision,
                    previous.map(|p| Pin::of(revision - 1, p)).as_ref(),
                    &names_writer(&w),
                )
                .unwrap(),
            )
        };

    // None written yet: every machine shows its chain name.
    let view = b.names_open(USER, None, None, none.clone(), NOW).unwrap();
    assert_eq!(
        (
            view["revision"].as_u64(),
            view["machines"][0]["name"].as_str(),
            view["machines"][1]["handle"].as_str()
        ),
        (Some(0), Some("studio"), Some("laptop"))
    );
    // The first write, from the browser.
    let out = b
        .names_write(
            USER,
            &host,
            json!({"op": "rename", "name": "Elvinas' Arch"}),
            NOW,
        )
        .unwrap();
    assert_eq!(
        out["message"],
        "Renamed studio to \"Elvinas' Arch\" (elvinas-arch)."
    );
    assert_eq!(
        out["ring"],
        "studio is now elvinas-arch (renamed by a browser)"
    );
    let (r1, revision, replaces) = names_put(&out);
    assert_eq!((revision, replaces), (1, 0));
    let held = names::open(
        &r1,
        1,
        USER,
        None,
        &Reader {
            keys: &w.keys,
            chain: &w.chain,
        },
    )
    .unwrap();
    assert_eq!(held.signer.to_string(), me);

    // The same name again changes nothing: nothing is signed or rung.
    b.names_open(USER, None, Some((&r1, 1)), none.clone(), NOW)
        .unwrap();
    let same = b
        .names_write(
            USER,
            &host,
            json!({"op": "rename", "name": "Elvinas' Arch"}),
            NOW,
        )
        .unwrap();
    assert_eq!(
        (
            same["outcome"].as_str(),
            same.get("request"),
            same.get("ring")
        ),
        (Some("unchanged"), None, None),
        "{same}"
    );

    // Kept at revision 1; a machine writes revision 2.
    let (n2, r2) = machine(
        &held.names,
        Change::AliasAdd {
            alias: "box".into(),
        },
        &second,
        2,
        Some(&r1),
    );
    let view = b
        .names_open(USER, Some((&r1, 1)), Some((&r2, 2)), none.clone(), NOW)
        .unwrap();
    assert_eq!(
        (
            view["revision"].as_u64(),
            &view["refused"],
            &view["machines"][1]["aliases"]
        ),
        (Some(2), &Value::Null, &json!(["box"]))
    );
    // Kept at 2: revision 1 served again is a rollback, none served is one
    // too, another revision 2 a fork, a revision 3 not chaining from 2 a
    // broken chain; each shows the kept one, and says why.
    let (_, fork) = machine(
        &held.names,
        Change::AliasAdd {
            alias: "other".into(),
        },
        &second,
        2,
        Some(&r1),
    );
    let (_, unchained) = machine(&n2, Change::Clear, &host, 3, Some(&fork));
    for (served, why) in [
        (
            Some((&r1[..], 1)),
            "version 1 of a record this device has seen at version 2",
        ),
        (
            None,
            "version 0 of a record this device has seen at version 2",
        ),
        (Some((&fork[..], 2)), "conflicting version 2"),
        (
            Some((&unchained[..], 3)),
            "version 3 of the record does not follow",
        ),
    ] {
        let view = b
            .names_open(USER, Some((&r2, 2)), served, none.clone(), NOW)
            .unwrap();
        assert_eq!(
            (view["revision"].as_u64(), &view["machines"][1]["aliases"]),
            (Some(2), &json!(["box"])),
            "{why}"
        );
        let refused = view["refused"].as_str().unwrap();
        assert!(
            refused.starts_with(
                "the machine names the registry serves are refused, and the last good ones kept: "
            ) && refused.contains(why),
            "{refused}"
        );
        // And nothing is written on top of a refused record.
        let out = b
            .names_write(USER, &host, json!({"op": "clear"}), NOW)
            .unwrap();
        assert_eq!(
            (out["outcome"].as_str(), out["code"].as_str()),
            (Some("refused"), Some("names_refused")),
            "{why}"
        );
    }

    // A write on revision 2 meets a conflict: a machine wrote revision 3
    // first, taking "studio-2" for the second machine. Made again on 3,
    // the browser's alias for the first collides now, and is refused.
    let view = b
        .names_open(USER, Some((&r2, 2)), Some((&r2, 2)), none.clone(), NOW)
        .unwrap();
    assert_eq!(view["refused"], Value::Null);
    assert_eq!(
        b.names_write(
            USER,
            &host,
            json!({"op": "aliasAdd", "alias": "Studio 2"}),
            NOW
        )
        .unwrap()["outcome"],
        "signed"
    );
    let (n3, r3) = machine(
        &n2,
        Change::AliasAdd {
            alias: "studio-2".into(),
        },
        &second,
        3,
        Some(&r2),
    );
    b.names_open(USER, Some((&r2, 2)), Some((&r3, 3)), none.clone(), NOW)
        .unwrap();
    let out = b.names_retry(USER, NOW).unwrap();
    assert_eq!(
        (
            out["outcome"].as_str(),
            out["code"].as_str(),
            out["message"].as_str()
        ),
        (
            Some("refused"),
            Some("name_taken"),
            Some("\"studio-2\" is already an alias of laptop.")
        )
    );
    assert!(
        b.names_retry(USER, NOW).is_err(),
        "a refused change is done: nothing waits to be made again"
    );
    // A change refused because the record is (a rollback) does not wait
    // either: a later conflict does not make it on a good record.
    b.names_open(USER, Some((&r3, 3)), Some((&r2, 2)), none.clone(), NOW)
        .unwrap();
    assert_eq!(
        b.names_write(
            USER,
            &host,
            json!({"op": "aliasAdd", "alias": "later"}),
            NOW
        )
        .unwrap()["code"],
        "names_refused"
    );
    assert!(b.names_retry(USER, NOW).is_err());

    // Another conflict on 3: made again on the machine's 4, it goes
    // through as revision 5, both changes in it, verified on a machine.
    b.names_open(USER, Some((&r3, 3)), Some((&r3, 3)), none.clone(), NOW)
        .unwrap();
    assert_eq!(
        b.names_write(USER, &host, json!({"op": "aliasAdd", "alias": "arch"}), NOW)
            .unwrap()["revision"],
        4
    );
    let (n4, r4) = machine(
        &n3,
        Change::Rename {
            name: "Laptop Two".into(),
        },
        &second,
        4,
        Some(&r3),
    );
    b.names_open(USER, Some((&r3, 3)), Some((&r4, 4)), none.clone(), NOW)
        .unwrap();
    let out = b.names_retry(USER, NOW).unwrap();
    assert_eq!(
        (
            out["outcome"].as_str(),
            out["revision"].as_u64(),
            out["replaces"].as_u64()
        ),
        (Some("signed"), Some(5), Some(4)),
        "{out}"
    );
    let (r5, _, _) = names_put(&out);
    let held = names::open(
        &r5,
        5,
        USER,
        Some(&Pin::of(4, &r4)),
        &Reader {
            keys: &w.keys,
            chain: &w.chain,
        },
    )
    .unwrap();
    assert_eq!(
        (
            held.names.machines[&host].aliases.clone(),
            held.names.machines[&second].name.clone()
        ),
        (vec!["arch".to_string()], n4.machines[&second].name.clone())
    );

    // That write met a conflict again: reported, as the CLI reports it, and
    // nothing waits after.
    let (_, r5m) = machine(&n4, Change::Clear, &second, 5, Some(&r4));
    b.names_open(USER, Some((&r4, 4)), Some((&r5m, 5)), none.clone(), NOW)
        .unwrap();
    let out = b.names_retry(USER, NOW).unwrap();
    assert_eq!(
        (
            out["outcome"].as_str(),
            out["code"].as_str(),
            out["message"].as_str()
        ),
        (
            Some("refused"),
            Some("conflict"),
            Some(
                "another change to your machine names landed while this one was written (now revision 5); run it again"
            )
        )
    );
    assert!(
        b.names_retry(USER, NOW).is_err(),
        "nothing waits on a conflict now"
    );
    // Another person's names are not written on what this one opened, and
    // a lock forgets what was opened.
    assert!(
        b.names_write("someone-else", &host, json!({"op": "clear"}), NOW)
            .is_err()
    );
    b.lock();
    assert!(
        b.names_write(USER, &host, json!({"op": "clear"}), NOW)
            .is_err()
    );
}

// ------------------------------------------------- adding a machine by link

fn add_vectors() -> Value {
    serde_json::from_str(include_str!(
        "../../../gruntas-core/tests/fixtures/add_machine_vectors.json"
    ))
    .unwrap()
}

/// An RFC 3339 time in UTC, whole seconds, `ms` after the Unix epoch.
fn at(ms: i64) -> String {
    jiff::Timestamp::from_second(ms.div_euclid(1000))
        .unwrap()
        .to_string()
}

/// B05 (the onboarding-link spec, D7 step 3): the module signs the
/// `AddMachine` act as the shared vectors say, under the approval key from
/// the vectors' seed; and never one that lapses more than 10 minutes ahead,
/// one already lapsed, or a browser's.
pub fn b05_the_add_act_signs_as_the_shared_vectors_say<A: Api>() {
    let v = add_vectors();
    let seed = e2e::unhex(v["seed"].as_str().unwrap()).unwrap();
    let mut b = A::new(ORIGIN).unwrap();
    for c in v["acts"].as_array().unwrap() {
        let expires: jiff::Timestamp = c["act"]["expires"].as_str().unwrap().parse().unwrap();
        let lapses = expires.as_millisecond();
        // Exactly ten minutes ahead, and a moment before it lapses.
        for now in [lapses - 600_000, lapses - 1_000] {
            let a = b.approve_add_machine(&seed, c["act"].clone(), now).unwrap();
            assert_eq!(a["key"], v["key"]);
            assert_eq!(a["signature"], c["signature"]);
        }
        assert!(
            b.approve_add_machine(&seed, c["act"].clone(), lapses - 601_000)
                .unwrap_err()
                .contains("at most 10 minutes"),
            "past ten minutes"
        );
        assert!(
            b.approve_add_machine(&seed, c["act"].clone(), lapses)
                .unwrap_err()
                .contains("expired")
        );
        let mut browser = c["act"].clone();
        browser["kind"] = json!("browser");
        assert!(
            b.approve_add_machine(&seed, browser, lapses - 60_000)
                .is_err(),
            "only a machine is added by a link"
        );
        let mut long = c["act"].clone();
        long["keyHash"] = json!("6bfc2d4420fbe02900e15982d647826ccdb6246da31b9b5fb09cc181f7aeab5b");
        assert!(
            b.approve_add_machine(&seed, long, lapses - 60_000).is_err(),
            "the key hash is the link's 16 symbols"
        );
    }
}

/// B05 (D7 step 4): the order, the act, its approval and the code, is
/// sealed to a machine on the list as the POST that carries a host
/// command, opens only there as `add_machine::Order`, and carries the act
/// and the code nowhere in the clear; never to this browser, the recovery
/// kit, a stranger or for another person. The add link's request is signed
/// for its GET and its claim's POST, and nothing else under its route.
pub fn b05_an_add_is_sealed_to_a_machine_only<A: Api>() {
    let mut w = World::new();
    let (mut b, _, id) = paired::<A>(&mut w);
    let (host, me) = (w.host.id(), DeviceId::parse(&id).unwrap());
    let seed = [7u8; 32];
    let act = json!({"person": USER, "request": "7k2m9x4hq3n8d", "kind": "machine", "keyHash": "bjy552dv0q9pbbhj", "name": "studio-mac", "os": "macOS", "expires": at(NOW + 600_000)});
    let approval = b.approve_add_machine(&seed, act.clone(), NOW).unwrap();
    let post = b
        .seal_add_machine(
            USER,
            &host.to_string(),
            act.clone(),
            approval.clone(),
            "ab3dk7pq",
            NOW,
        )
        .unwrap();
    let cid = post["commandId"].as_str().unwrap().to_string();
    let r = &post["request"];
    assert_eq!(
        (r["method"].as_str().unwrap(), r["target"].as_str().unwrap()),
        (
            "POST",
            format!("/v1/users/{USER}/devices/{host}/commands").as_str()
        )
    );
    let body = r["body"].as_str().unwrap();
    for clear in [
        "ab3dk7pq",
        "AB3DK7PQ",
        "bjy552dv0q9pbbhj",
        "studio-mac",
        "7k2m9x4hq3n8d",
        approval["signature"].as_str().unwrap(),
    ] {
        assert!(!body.contains(clear), "{clear} in the clear");
    }
    let parsed: Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed["command"]["id"], cid.as_str());
    let sealed = e2e::unhex(parsed["command"]["sealed"].as_str().unwrap()).unwrap();
    let opened =
        gruntas_core::add_machine::Order::open(&sealed, &cid, &me, &host, &w.keys, &w.chain)
            .unwrap();
    assert_eq!(serde_json::to_value(opened.act()).unwrap(), act);
    assert!(
        e2e::open_from_person(
            &sealed,
            Label::HostCommand,
            &host_command::binding(&cid, &me, &host),
            &w.keys
        )
        .is_err(),
        "an order is no host command of another kind"
    );
    // To a machine only, and for the act's own person.
    for to in [
        me.to_string(),
        w.kit.id().to_string(),
        "00112233445566778899aabbccddeeff".to_string(),
        "nope".to_string(),
    ] {
        assert!(
            b.seal_add_machine(USER, &to, act.clone(), approval.clone(), "ab3dk7pq", NOW)
                .is_err(),
            "{to}"
        );
    }
    assert!(
        b.seal_add_machine(
            "u_other",
            &host.to_string(),
            act.clone(),
            approval.clone(),
            "ab3dk7pq",
            NOW
        )
        .is_err()
    );
    assert!(
        b.seal_add_machine(
            USER,
            &host.to_string(),
            act.clone(),
            approval.clone(),
            "ab3dk7p1",
            NOW
        )
        .is_err(),
        "not a code"
    );
    assert!(
        b.seal_add_machine(
            USER,
            &w.second.id().to_string(),
            act,
            approval,
            "ab3dk7pq",
            NOW
        )
        .is_ok()
    );
    // The request's read and its claim, and nothing else by its route.
    let claim = b
        .sign_request("POST", "/v1/pairing_links/7k2m9x4hq3n8d/claim", NOW)
        .unwrap();
    assert_eq!(
        (claim["method"].as_str().unwrap(), claim["body"].clone()),
        ("POST", Value::Null)
    );
    assert!(
        b.sign_request("GET", "/v1/pairing_links/7k2m9x4hq3n8d", NOW)
            .is_ok()
    );
    for (m, t) in [
        ("POST", "/v1/pairing_links/7k2m9x4hq3n8d"),
        ("GET", "/v1/pairing_links/7k2m9x4hq3n8d/claim"),
        ("PUT", "/v1/pairing_links/7k2m9x4hq3n8d"),
        ("GET", "/v1/pairing_links/7K2M9X4HQ3N8D"),
        ("GET", "/v1/pairing_links/7k2m9x4hq3n8d?x=1"),
        ("GET", "/v1/pairing_mailboxes/7k2m9x4hq3n8d"),
        ("POST", "/v1/pairing_links"),
    ] {
        assert!(b.sign_request(m, t, NOW).is_err(), "{m} {t}");
    }
}

/// B06 (onboarding spec D9): a browser that pairs with its approval seed
/// carries that key's fingerprint to the machine pairing it, which pins it
/// with the pairing as its witness; one that pairs without carries none,
/// and a key published after the pairing is never pinned by it.
pub fn b06_a_browsers_pairing_carries_its_approval_key_for_the_machine_to_pin<A: Api>() {
    use gruntas_core::add_machine::{self, PinWitness};
    use gruntas_core::approval::{ApprovalKey, Listed};
    let seed = [0x42u8; 32];
    let key = ApprovalKey::from_seed(&seed).unwrap();
    let mut w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    let (id, paired) = w
        .pair_carrying(&mut b, None, &mut Kept::default(), Some(&seed))
        .unwrap();
    assert_eq!(
        paired.approval(),
        Some(key.fingerprint()),
        "the pairing carried the key the seed makes"
    );
    let device = DeviceId::parse(&id).unwrap();
    let listed = Listed {
        device,
        name: "Firefox".into(),
        fingerprint: key.fingerprint(),
    };
    let pin = add_machine::pin(
        USER,
        &w.host.id(),
        &w.host.signing,
        &listed,
        PinWitness::Paired(&paired),
    )
    .unwrap();
    assert_eq!(
        (pin.device.as_str(), pin.fingerprint.as_str()),
        (id.as_str(), key.fingerprint().as_str())
    );
    let later = Listed {
        fingerprint: ApprovalKey::from_seed(&[0x43; 32]).unwrap().fingerprint(),
        ..listed.clone()
    };
    assert!(
        add_machine::pin(
            USER,
            &w.host.id(),
            &w.host.signing,
            &later,
            PinWitness::Paired(&paired)
        )
        .is_err(),
        "a key published later"
    );

    let mut w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    let (id, bare) = w
        .pair_carrying(&mut b, None, &mut Kept::default(), None)
        .unwrap();
    assert_eq!(bare.approval(), None);
    let listed = Listed {
        device: DeviceId::parse(&id).unwrap(),
        ..listed
    };
    assert!(
        add_machine::pin(
            USER,
            &w.host.id(),
            &w.host.signing,
            &listed,
            PinWitness::Paired(&bare)
        )
        .is_err(),
        "nothing carried, nothing pinned"
    );
    // A host on a CLI from before B06 reads no key: the browser carries
    // none, and pairs as before.
    let mut w = World {
        older_host: true,
        ..World::new()
    };
    let mut b = A::new(ORIGIN).unwrap();
    let (_, older) = w
        .pair_carrying(&mut b, None, &mut Kept::default(), Some(&seed))
        .unwrap();
    assert_eq!(
        older.approval(),
        None,
        "an older host pairs the browser, with nothing to pin"
    );
    // A seed that makes no key is refused before anything goes out.
    let mut b = A::new(ORIGIN).unwrap();
    assert!(
        b.pair_start_with_approval(
            "Firefox",
            "linux",
            USER,
            &w.host.id().to_string(),
            "ABCD-EFGH",
            &[1; 31]
        )
        .is_err()
    );
}

// ------------------------------------------------ B09: restore from a passkey

/// The credential id the scenarios' passkey has, unpadded base64url.
pub const CREDENTIAL: &str = "q1Yt0r2c9x8wPZb7mL4kHg";

/// A browser paired carrying the approval key from `seed`, and the restore
/// blob its pairing sealed, as the PUT that publishes it carries it.
fn paired_with_blob<A: Api>(w: &mut World, seed: &[u8]) -> (A, String, Vec<u8>) {
    let mut b = A::new(ORIGIN).unwrap();
    let mut kept = Kept::default();
    let (id, _) = w
        .pair_carrying(&mut b, None, &mut kept, Some(seed))
        .unwrap();
    let put = b.sign_restore_blob(CREDENTIAL, NOW).unwrap();
    assert_eq!(
        (put["method"].as_str(), put["target"].as_str()),
        (
            Some("PUT"),
            Some(format!("/v1/browser_blobs/{CREDENTIAL}").as_str())
        )
    );
    assert!(
        put["headers"]["X-Krowk-Signature"].is_string(),
        "signed as this browser"
    );
    let body: Value = serde_json::from_str(put["body"].as_str().unwrap()).unwrap();
    let sealed = e2e::unhex(body["browser_blob"]["sealed"].as_str().unwrap()).unwrap();
    (b, id, sealed)
}

/// A fresh browser's module, the blob opened with `seed` and the list `entries` held to it.
fn restore<A: Api>(
    seed: &[u8],
    sealed: &[u8],
    entries: &[SignedEntry],
) -> (A, Result<Value, String>) {
    let mut f = A::new(ORIGIN).unwrap();
    let opened = f.restore_open(seed, sealed);
    let r = opened.and_then(|_| f.restore_finish(entries, None));
    (f, r)
}

/// D11, R-ONB2-15: a fresh browser, from the blob its pairing published and
/// the passkey's approval seed alone (one prompt gives it), is that browser
/// again: it reads the person's list as that browser, holds it to the head
/// the blob sealed, keeps the keys, and approves an add the host opens as
/// from it.
pub fn b09_a_fresh_browser_restores_from_the_blob_and_approves<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, id, sealed) = paired_with_blob::<A>(&mut w, &seed);
    assert!(sealed.len() <= 4096, "within what the registry keeps");
    // A machine added since the pairing: a list newer than the sealed head is taken.
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Add(Dev::new("tower", Kind::Device).subject())],
            w.host.id(),
            &w.host.signing,
            T + 9,
        )
        .unwrap();
    w.entries.extend(batch.entries);
    w.chain = next;

    let mut f = A::new(ORIGIN).unwrap();
    let opened = f.restore_open(&seed, &sealed).unwrap();
    assert_eq!(
        (opened["userId"].as_str(), opened["account"].as_str()),
        (Some(USER), Some("ada@example.com"))
    );
    // While it restores, the blob's keys sign the list's reads, and nothing else.
    let read = f
        .sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
        .unwrap();
    assert_eq!(
        read["headers"]["X-Krowk-Device"],
        id.as_str(),
        "read as the browser restored"
    );
    assert!(
        f.sign_request("GET", &format!("/v1/users/{USER}/devices?after=3"), NOW)
            .is_ok()
    );
    for (m, t) in [
        ("GET", "/v1/pairing_links/7k2m9x4hq3n8d".to_string()),
        ("GET", format!("/v1/users/{USER}/records/approvalKeys")),
        ("GET", "/v1/users/someone-else/devices".to_string()),
        ("POST", format!("/v1/users/{USER}/devices")),
    ] {
        assert!(f.sign_request(m, &t, NOW).is_err(), "{m} {t}");
    }
    assert!(
        f.take_writes().is_empty(),
        "nothing is kept before the list is held to the blob"
    );
    let state = f.restore_finish(&w.entries, None).unwrap();
    assert_eq!(
        (state["paired"].as_bool(), state["device"]["id"].as_str()),
        (Some(true), Some(id.as_str()))
    );
    assert_eq!(state["listSeq"].as_u64(), Some(w.chain.head().seq));
    // The keys are the keystore's writes, kept and restored as any pairing's.
    let mut kept = Kept::default();
    kept.keep(f.take_writes());
    let mut again: A = kept.load();
    assert_eq!(again.state().unwrap()["paired"], true);
    // The click: the same seed approves, and the host opens the order as from this browser.
    let act = json!({"person": USER, "request": "7k2m9x4hq3n8d", "kind": "machine", "keyHash": "bjy552dv0q9pbbhj", "name": "studio-mac", "os": "macOS", "expires": at(NOW + 600_000)});
    let approval = again.approve_add_machine(&seed, act.clone(), NOW).unwrap();
    let post = again
        .seal_add_machine(
            USER,
            &w.host.id().to_string(),
            act,
            approval,
            "ab3dk7pq",
            NOW,
        )
        .unwrap();
    let body: Value = serde_json::from_str(post["request"]["body"].as_str().unwrap()).unwrap();
    let order = e2e::unhex(body["command"]["sealed"].as_str().unwrap()).unwrap();
    let me = DeviceId::parse(&id).unwrap();
    assert!(
        gruntas_core::add_machine::Order::open(
            &order,
            post["commandId"].as_str().unwrap(),
            &me,
            &w.host.id(),
            &w.keys,
            &w.chain
        )
        .is_ok()
    );
    // A restored browser is restored once: it holds keys now.
    assert!(again.restore_open(&seed, &sealed).is_err());
    assert!(f.restore_open(&seed, &sealed).is_err());
}

/// D11: the list a restore reads must reach the head the blob sealed and
/// hold it there. Shorter (rolled back), or another list: refused,
/// keeping nothing.
pub fn b09_a_rolled_back_list_is_refused<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, _, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let rolled_back = &w.entries[..w.entries.len() - 1];
    let (mut f, r) = restore::<A>(&seed, &sealed, rolled_back);
    assert!(
        r.unwrap_err().contains("device_list_refused"),
        "a list older than the sealed head"
    );
    assert!(
        f.take_writes().is_empty() && f.state().unwrap()["paired"] == false,
        "nothing kept"
    );
    let (_, r) = restore::<A>(&seed, &sealed, &World::new().entries);
    assert!(
        r.unwrap_err().contains("device_list_reset"),
        "another person's list"
    );
    // The honest list restores.
    assert!(restore::<A>(&seed, &sealed, &w.entries).1.is_ok());
}

/// D11: a browser removed from the list since its blob was sealed restores
/// nothing, and keeps nothing.
pub fn b09_a_removed_browsers_blob_restores_nothing<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, id, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let me = DeviceId::parse(&id).unwrap();
    let mine = Subject::of(w.chain.devices().iter().find(|d| d.id() == me).unwrap());
    let (_, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(mine)],
            w.host.id(),
            &w.host.signing,
            T + 5,
        )
        .unwrap();
    let all = [w.entries.clone(), batch.entries].concat();
    let (mut f, r) = restore::<A>(&seed, &sealed, &all);
    assert!(r.unwrap_err().contains("device_removed"));
    assert!(
        f.take_writes().is_empty() && f.state().unwrap()["device"].is_null(),
        "nothing kept"
    );
}

/// D9, D11: under lock mode, the machine pairing a browser says so, and the
/// browser seals no blob: there is nothing to publish.
pub fn b09_lock_mode_publishes_nothing<A: Api>() {
    let mut w = World {
        lock_mode: true,
        ..World::new()
    };
    let mut b = A::new(ORIGIN).unwrap();
    w.pair_carrying(&mut b, None, &mut Kept::default(), Some(&[0x42; 32]))
        .unwrap();
    assert_eq!(b.sign_restore_blob(CREDENTIAL, NOW).unwrap(), Value::Null);
    // Nor without an approval key, which is what seals it.
    let mut w = World::new();
    let mut b = A::new(ORIGIN).unwrap();
    w.pair_carrying(&mut b, None, &mut Kept::default(), None)
        .unwrap();
    assert_eq!(b.sign_restore_blob(CREDENTIAL, NOW).unwrap(), Value::Null);
    // And the PUT names only a credential id.
    let (mut b, _, _) = paired_with_blob::<A>(&mut World::new(), &[0x42; 32]);
    for bad in [
        "short",
        "q1Yt0r2c9x8wPZb7mL4kHg/../x",
        "q1Yt0r2c9x8wPZb7mL4kHg==",
        "",
    ] {
        assert!(b.sign_restore_blob(bad, NOW).is_err(), "{bad}");
    }
}

/// R-ONB2-19 (B11's hostile cases, built here): a blob that is another
/// passkey's or another browser's, one changed in transit, one cut short,
/// or none at all opens nothing, keeps nothing, and signs nothing.
pub fn b09_a_swapped_forged_or_withheld_blob_restores_nothing<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, _, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let (_, _, theirs) = paired_with_blob::<A>(&mut World::new(), &[0x99; 32]);
    let mut flipped = sealed.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    let mut newer = sealed.clone();
    newer[0] = 2;
    for (why, seed, blob) in [
        ("another passkey's blob", &seed, &theirs[..]),
        ("this blob under another passkey", &[0x99; 32], &sealed[..]),
        ("a changed byte", &seed, &flipped[..]),
        ("another format", &seed, &newer[..]),
        ("cut short", &seed, &sealed[..30]),
        ("withheld", &seed, &[][..]),
    ] {
        let mut f = A::new(ORIGIN).unwrap();
        assert!(f.restore_open(seed, blob).is_err(), "{why}");
        assert!(
            f.restore_finish(&w.entries, None).is_err(),
            "{why}: nothing to finish"
        );
        assert!(
            f.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
                .is_err(),
            "{why}: signs nothing"
        );
        assert!(f.take_writes().is_empty(), "{why}: keeps nothing");
    }
}

/// D11 after a rotation (the advisor's finding): a device removed since the
/// blob was sealed rotated the user key, so the restore reads this
/// browser's own wrap as it restores, and takes it up before anything is
/// kept. Without it, or with another device's wrap, nothing is kept.
pub fn b09_a_restore_after_a_rotation_takes_up_the_wrap_before_keeping_anything<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, id, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let me = DeviceId::parse(&id).unwrap();
    let second = w.second.subject();
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(second)],
            w.host.id(),
            &w.host.signing,
            T + 5,
        )
        .unwrap();
    assert_eq!(next.generation(), 2);
    let all = [w.entries.clone(), batch.entries.clone()].concat();
    let links: Vec<String> = batch.links.iter().map(|l| e2e::hex(l)).collect();
    let mine = json!({"generation": 2, "wrappedKey": e2e::hex(&batch.wraps.iter().find(|(d, _)| *d == me).unwrap().1), "links": links});
    let theirs = json!({"generation": 2, "wrappedKey": e2e::hex(&batch.wraps.iter().find(|(d, _)| *d == w.host.id()).unwrap().1), "links": links});
    for (why, wraps) in [
        ("no wrap", None),
        ("another device's wrap", Some(theirs)),
        (
            "no links back down",
            Some(json!({"generation": 2, "wrappedKey": mine["wrappedKey"], "links": []})),
        ),
    ] {
        let mut f = A::new(ORIGIN).unwrap();
        f.restore_open(&seed, &sealed).unwrap();
        assert!(f.restore_finish(&all, wraps).is_err(), "{why}");
        assert!(f.take_writes().is_empty(), "{why}: nothing kept");
    }
    let mut f = A::new(ORIGIN).unwrap();
    f.restore_open(&seed, &sealed).unwrap();
    // Its own wrap is a read the restoring keys sign; another device's is not.
    assert!(
        f.sign_request("GET", &format!("/v1/users/{USER}/devices/{id}/key"), NOW)
            .is_ok()
    );
    assert!(
        f.sign_request(
            "GET",
            &format!("/v1/users/{USER}/devices/{}/key", w.host.id()),
            NOW
        )
        .is_err()
    );
    let state = f.restore_finish(&all, Some(mine)).unwrap();
    assert_eq!(
        (
            state["paired"].as_bool(),
            state["heldGeneration"].as_u64(),
            state["listGeneration"].as_u64()
        ),
        (Some(true), Some(2), Some(2))
    );
    // Restored, it signs as any paired browser does.
    assert!(
        f.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
            .is_ok()
    );
}

/// A restore and a pairing never interleave in one module: the restoring
/// keys would sign the pairing's blob, and a pairing's keys a restore's reads.
pub fn b09_a_restore_and_a_pairing_do_not_interleave<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, _, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let mut f = A::new(ORIGIN).unwrap();
    f.restore_open(&seed, &sealed).unwrap();
    assert!(
        f.pair_start_with_approval(
            "Firefox",
            "linux",
            USER,
            &w.host.id().to_string(),
            "ABCD-EFGH",
            &seed
        )
        .is_err()
    );
    assert!(f.sign_restore_blob(CREDENTIAL, NOW).is_err());
    let mut g = A::new(ORIGIN).unwrap();
    let a =
        gruntas_core::pairing::PairA::new(PeerKind::SamePersonDevice, USER, w.host.id()).unwrap();
    g.pair_start_with_approval(
        "Firefox",
        "linux",
        USER,
        &w.host.id().to_string(),
        &a.code().to_string(),
        &seed,
    )
    .unwrap();
    assert!(
        g.restore_open(&seed, &sealed).is_err(),
        "a pairing under way"
    );
}

/// The security review's Major 1: between `restore_open` and
/// `restore_finish` the blob's keys sign the restore's two reads and
/// nothing else. Every other signer refuses, however its own checks would
/// have gone; finished, the same calls sign as the restored browser.
pub fn b09_a_restoring_browser_signs_nothing_but_its_two_reads<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (_, id, sealed) = paired_with_blob::<A>(&mut w, &seed);
    let mut f = A::new(ORIGIN).unwrap();
    f.restore_open(&seed, &sealed).unwrap();
    let prefs = json!({"classes": {}, "timeZone": "Europe/Vilnius"});
    let host = w.host.id().to_string();
    let refused: Vec<(&str, Result<Value, String>)> = vec![
        (
            "telegram binding, this person",
            f.sign_telegram_binding(USER, "query_id=1&user=2&hash=3", NOW),
        ),
        (
            "telegram binding, another person",
            f.sign_telegram_binding("u_someone_else", "query_id=1&user=2&hash=3", NOW),
        ),
        (
            "ring preferences",
            f.sign_preferences(USER, prefs.clone(), NOW),
        ),
        ("restore blob", f.sign_restore_blob(CREDENTIAL, NOW)),
        (
            "host command",
            f.seal_host_command(USER, &host, json!({"type": "ping"}), NOW),
        ),
        ("approval key", f.approval_key_put(USER, &seed, None)),
        (
            "record write",
            f.record_write(
                USER,
                None,
                0,
                json!({"kind": "telegram", "enabled": true}),
                &seed,
                NOW,
            ),
        ),
        (
            "names write",
            f.names_write(USER, &host, json!({"rename": {"name": "x"}}), NOW),
        ),
        (
            "a list write",
            f.sign_request("POST", &format!("/v1/users/{USER}/devices"), NOW),
        ),
        (
            "an add link's read",
            f.sign_request("GET", "/v1/pairing_links/7k2m9x4hq3n8d", NOW),
        ),
    ];
    for (what, r) in refused {
        assert!(r.is_err(), "{what} signed while restoring: {r:?}");
    }
    for r in [
        f.sign_telegram_binding("u_someone_else", "query_id=1&user=2&hash=3", NOW),
        f.sign_preferences(USER, prefs.clone(), NOW),
    ] {
        let e = r.unwrap_err();
        assert!(
            e.contains("being restored"),
            "refused because it is restoring, not for a shape: {e}"
        );
    }
    assert!(
        f.take_writes().is_empty(),
        "no refused signer made a key that would stand in the restore's way"
    );
    // The two reads it is for still sign; finished, the browser signs as itself.
    assert!(
        f.sign_request("GET", &format!("/v1/users/{USER}/devices"), NOW)
            .is_ok()
    );
    assert!(
        f.sign_request("GET", &format!("/v1/users/{USER}/devices/{id}/key"), NOW)
            .is_ok()
    );
    f.restore_finish(&w.entries, None).unwrap();
    let put = f.sign_preferences(USER, prefs, NOW).unwrap();
    assert_eq!(put["headers"]["X-Krowk-Device"], id.as_str());
    assert!(
        f.sign_telegram_binding(USER, "query_id=1&user=2&hash=3", NOW)
            .is_ok()
    );
}

/// The sealed bytes a blob PUT carries.
fn blob_of(put: &Value) -> Vec<u8> {
    let body: Value = serde_json::from_str(put["body"].as_str().unwrap()).unwrap();
    e2e::unhex(body["browser_blob"]["sealed"].as_str().unwrap()).unwrap()
}

/// The security review's Major 3: the blob's head is re-sealed at each add.
/// A registry can still roll a restoring browser's list back to the head
/// its blob sealed, but that head is now the browser's last add, not its
/// pairing: a removal (and its rotation) before that add can no longer be
/// hidden. A rollback to the pairing's head, which the pairing's own blob
/// takes, the re-sealed one refuses.
pub fn b09_an_add_re_seals_the_blob_at_the_head_it_took<A: Api>() {
    let seed = [0x42u8; 32];
    let mut w = World::new();
    let (mut b, id, at_pairing) = paired_with_blob::<A>(&mut w, &seed);
    let me = DeviceId::parse(&id).unwrap();
    let paired_len = w.entries.len();
    // Since the pairing: a machine removed (the user key rotated), then the add's ceremony takes the list and the key.
    let (next, batch) = w
        .chain
        .batch(
            w.keys.newest(),
            vec![Change::Remove(w.second.subject())],
            w.host.id(),
            &w.host.signing,
            T + 5,
        )
        .unwrap();
    w.entries.extend(batch.entries.clone());
    w.chain = next;
    let links: Vec<String> = batch.links.iter().map(|l| e2e::hex(l)).collect();
    let mine = json!({"generation": 2, "wrappedKey": e2e::hex(&batch.wraps.iter().find(|(d, _)| *d == me).unwrap().1), "links": links});
    b.adopt_device_list(&w.entries).unwrap();
    // Not before the key is taken up: the blob would hold a key behind its list.
    assert!(
        b.sign_restore_reseal(USER, Some("ada@example.com"), &seed, CREDENTIAL, NOW)
            .unwrap_err()
            .contains("user_key_behind")
    );
    b.adopt_key_generation(mine).unwrap();
    let put = b
        .sign_restore_reseal(USER, Some("ada@example.com"), &seed, CREDENTIAL, NOW)
        .unwrap();
    assert_eq!(
        (put["method"].as_str(), put["target"].as_str()),
        (
            Some("PUT"),
            Some(format!("/v1/browser_blobs/{CREDENTIAL}").as_str())
        )
    );
    assert_eq!(
        put["headers"]["X-Krowk-Device"],
        id.as_str(),
        "signed as this browser"
    );
    let resealed = blob_of(&put);
    assert!(resealed.len() <= 4096);
    // The registry rolls the list back to the pairing's head, hiding the removal.
    let rolled_back = &w.entries[..paired_len];
    assert!(
        restore::<A>(&seed, &at_pairing, rolled_back).1.is_ok(),
        "the pairing's blob takes it: the limit a re-seal narrows"
    );
    let (mut f, r) = restore::<A>(&seed, &resealed, rolled_back);
    assert!(
        r.unwrap_err().contains("device_list_refused"),
        "the re-sealed blob refuses it"
    );
    assert!(f.take_writes().is_empty(), "keeping nothing");
    // The honest list restores, at generation 2, with no wrap to read.
    let (_, r) = restore::<A>(&seed, &resealed, &w.entries);
    let state = r.unwrap();
    assert_eq!(
        (state["paired"].as_bool(), state["heldGeneration"].as_u64()),
        (Some(true), Some(2))
    );
    let opened = A::new(ORIGIN)
        .unwrap()
        .restore_open(&seed, &resealed)
        .unwrap();
    assert_eq!(
        (
            opened["userId"].as_str(),
            opened["account"].as_str(),
            opened["device"].as_str()
        ),
        (Some(USER), Some("ada@example.com"), Some(id.as_str()))
    );
    // Only another seed's blob, refused as a credential id, or an account that is no email.
    assert!(restore::<A>(&[0x99; 32], &resealed, &w.entries).1.is_err());
    assert!(
        b.sign_restore_reseal(USER, None, &seed, "short", NOW)
            .is_err()
    );
    assert!(
        b.sign_restore_reseal("../x", None, &seed, CREDENTIAL, NOW)
            .is_err()
    );
    let odd = blob_of(
        &b.sign_restore_reseal(USER, Some("Done. Add it"), &seed, CREDENTIAL, NOW)
            .unwrap(),
    );
    assert_eq!(
        A::new(ORIGIN).unwrap().restore_open(&seed, &odd).unwrap()["account"],
        Value::Null,
        "an account that is no email is sealed as none"
    );
    // Nothing to re-seal in a browser that isn't paired, or is being restored.
    assert!(
        A::new(ORIGIN)
            .unwrap()
            .sign_restore_reseal(USER, None, &seed, CREDENTIAL, NOW)
            .is_err()
    );
    let mut f = A::new(ORIGIN).unwrap();
    f.restore_open(&seed, &resealed).unwrap();
    assert!(
        f.sign_restore_reseal(USER, None, &seed, CREDENTIAL, NOW)
            .is_err()
    );
}
