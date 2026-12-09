//! Way A's enrolment, run (D15, R-ONB-26): gruntas-core's messages and
//! checks (`gruntas_core::enrol`, re-exported here) over a byte channel and
//! the registry. `join` is the new machine's side (B, `gruntas enrol
//! --stdio` over the ssh channel's stdin and stdout); `host` the side of
//! the machine already listed (A), over any channel.
//!
//! The order is the safety argument (crypto.md → Enrolment over a trusted
//! channel):
//!
//! 1. hello, accept, proof: A knows B holds both keys it named.
//! 2. A posts the device-list entry adding B, and B's wrap.
//! 3. B opens a keyless sign-in and sends A its confirm code; A approves it
//!    with a device-signed call naming B's device id; B collects the key
//!    with a request its own listed device key signs.
//! 4. A sends the pairing payload; B checks it and pins the chain.
//! 5. `joined`, then B's setup events, which A prints only once control
//!    characters are gone.
//!
//! No API key or user key crosses the channel: B's key comes from the
//! registry to B's signed request, and the user key travels only wrapped
//! to B's X25519 key. A drop before step 2 leaves B unlisted with nothing;
//! after it, listed with nothing it can use but its own keys; a re-run
//! completes it (OB12).

pub use gruntas_core::enrol::*;

use crate::device_chain::{Change, Chain, Kind, SignedEntry, Subject};
use crate::e2e::{self, DeviceKey, DeviceSigner, SigningKey};
use crate::keystore::Keystore;
use crate::pairing::NewDevice;
use crate::pairing_payload;
use crate::user_key::UserKeys;
use gruntas_api::sync::ListPost;
use gruntas_api::{CliAuthorization, Client, LoginAction};
use std::io::{BufRead, Read, Write};

/// The longest line read: the payload carries the whole chain.
const MAX_LINE: u64 = 32 << 20;

/// Why an enrolment stopped. For the person on A, and a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed(pub String);

impl<E: std::fmt::Display> From<E> for Failed {
    fn from(e: E) -> Failed {
        Failed(e.to_string())
    }
}

fn read(input: &mut dyn BufRead) -> Result<Option<Message>, Failed> {
    let mut line = String::new();
    let n = input.take(MAX_LINE).read_line(&mut line)?;
    if n == 0 {
        return Ok(None);
    }
    Message::parse(&line).map(Some).ok_or_else(|| Failed("the other machine sent a line that is not an enrolment message".into()))
}

fn expect(input: &mut dyn BufRead) -> Result<Message, Failed> {
    read(input)?.ok_or_else(|| Failed("the other machine closed the channel".into()))
}

fn send(output: &mut dyn Write, m: &Message) -> Result<(), Failed> {
    output.write_all(m.line().as_bytes())?;
    output.flush()?;
    Ok(())
}

/// What A prints of B's text: no control characters, so B cannot move
/// A's cursor or rewrite what A already showed.
pub fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() && !crate::device_chain::refused_in_name(*c)).collect()
}

// ------------------------------------------------------------------ B

/// The new machine as it enrols.
pub struct JoinSide<'a> {
    /// The registry's base URL.
    pub api: &'a str,
    pub store: &'a Keystore,
    pub name: String,
    pub os: String,
    /// This gruntas release.
    pub version: &'a str,
}

/// A join that finished: listed, keyed and signed in.
pub struct Joined {
    pub seq: u64,
    pub name: String,
}

/// B's side. `save` keeps the key the registry handed over — called once,
/// as soon as it is collected and held to A's person, since the registry
/// keeps no copy. A machine that already holds a user key is refused.
pub fn join(side: &JoinSide<'_>, input: &mut dyn BufRead, output: &mut dyn Write, save: &mut dyn FnMut(&CliAuthorization) -> Result<(), String>) -> Result<Joined, Failed> {
    let store = side.store;
    let device = store.device_key()?;
    let signing = store.signing_key()?;
    // A machine already set up is another run's to finish or refuse
    // (OB12): this one never overwrites keys or a sign-in it did not make.
    if store.user_keys()?.is_some() {
        return Err(Failed("this machine already holds a user key — it is set up already".into()));
    }
    let state = "new";
    let me = NewDevice { kind: Kind::Device, device: device.public(), signing: signing.public(), name: side.name.clone(), os: side.os.clone() };
    let (joiner, hi) = hello(me, side.version, state);
    send(output, &hi)?;
    let (accepted, proof) = joiner.receive_accept(&expect(input)?, &device, &signing)?;
    send(output, &proof)?;

    // The sign-in, keyless; every read of it signed by this device, which
    // is all the registry hands the key to.
    let signer = || -> Result<_, Failed> { Ok(DeviceSigner::new(device.id(), store.signing_key()?).shared()) };
    let keyless = Client::new(side.api, "").signed_by(signer()?);
    let auth = keyless.start_cli_authorization(LoginAction::Login, &accepted.me.name)?;
    send(output, &Message::ConfirmCode { code: auth.code.clone() })?;
    // A sends the payload only once it has approved the sign-in, so B
    // waits on the channel, not the registry: a drop ends this at once.
    let Message::Payload { payload } = expect(input)? else { return Err(Failed("the other machine sent no payload".into())) };
    let granted = keyless.collect_cli_authorization(&auth.slug)?;
    if granted.state != "approved" || granted.token.is_empty() {
        return Err(Failed("the sign-in was not approved".into()));
    }
    // Held to A's person before it is kept: a key for anyone else is
    // dropped, and whatever this machine held before stays.
    let keyed = Client::new(side.api, &granted.token).signed_by(signer()?);
    if keyed.user_id()? != accepted.user_id {
        return Err(Failed("the key the registry handed over is another person's".into()));
    }
    // Checked again before anything is kept: another gruntas run here may
    // have keyed this machine while it waited, and those keys stay.
    if store.user_keys()?.is_some() {
        return Err(Failed("this machine was given a user key while it waited — it is set up already".into()));
    }
    save(&granted).map_err(Failed)?;
    keyed.claim_key_device()?;

    let payload = e2e::unhex(&payload).ok_or_else(|| Failed("the payload is not hex".into()))?;
    let checked = pairing_payload::check(&payload, accepted.a_device, &accepted.me, &device)?;
    // No user key is held (above); this clears an unreadable leftover and
    // any device list a past setup left without one.
    store.forget_user_keys()?;
    store.save_user_keys(&checked.keys)?;
    store.save_device_list(&checked.entries)?;
    let seq = checked.chain.head().seq;
    send(output, &Message::Joined { seq, name: accepted.me.name.clone() })?;
    Ok(Joined { seq, name: accepted.me.name })
}

// ------------------------------------------------------------------ A

/// The listed machine as it adds another: its signed, keyed client, its
/// keys, and the device list it verified from its pin, with the user keys
/// at the generation it leaves current.
pub struct HostSide<'a> {
    pub client: &'a Client,
    pub device: &'a DeviceKey,
    pub signing: &'a SigningKey,
    pub entries: Vec<SignedEntry>,
    pub chain: Chain,
    pub keys: UserKeys,
}

/// A machine `host` added.
pub struct Enrolled {
    pub device: NewDevice,
    pub seq: u64,
}

/// A's side. `keep` pins the list once the new entry is posted; `on_event`
/// gets each of B's setup lines, already printable.
pub fn host(side: HostSide<'_>, input: &mut dyn BufRead, output: &mut dyn Write, keep: &mut dyn FnMut(&[SignedEntry]) -> Result<(), String>, on_event: &mut dyn FnMut(&str)) -> Result<Enrolled, Failed> {
    let HostSide { client, device, signing, mut entries, chain, keys } = side;
    let a_device = device.id();
    if Chain::verify(&entries, None).map(|c| c.head()).ok() != Some(chain.head()) {
        return Err(Failed("the entries are not the chain this machine verified".into()));
    }
    if !chain.devices().iter().any(|d| d.id() == a_device && d.kind == Kind::Device) {
        return Err(Failed("this machine is not a machine on your device list".into()));
    }
    let user_id = client.user_id()?;
    let listed: Vec<_> = chain.devices().iter().map(|d| (d.id(), d.name.clone())).collect();
    let (await_proof, accepted) = accept(&expect(input)?, a_device, &user_id, &listed)?;
    send(output, &accepted)?;
    let new = await_proof.receive_proof(&expect(input)?)?;
    let b_device = new.id();
    if chain.devices().iter().any(|d| d.id() == b_device) {
        return Err(Failed("the new machine is already on your device list".into()));
    }

    // The entry and the wrap first: B gets nothing until it is listed.
    let subject = Subject { kind: Kind::Device, name: new.name.clone(), os: new.os.clone(), device: new.device, signing: new.signing };
    let (next, batch) = chain.batch(keys.newest(), vec![Change::Add(subject)], a_device, signing, crate::clock::now())?;
    let wrapped = batch.wraps.iter().find(|(d, _)| *d == b_device).map(|(_, w)| w.clone()).ok_or_else(|| Failed("the new entry carried no wrap for the new machine".into()))?;
    client.append_device_list(&ListPost {
        entries: batch.entries.iter().map(|e| (e2e::hex(&e.bytes), e2e::hex(&e.signatures_bytes()))).collect(),
        links: batch.links.iter().map(|l| e2e::hex(l)).collect(),
        wraps: batch.wraps.iter().map(|(d, w)| (d.to_string(), e2e::hex(w))).collect(),
        start_over: false,
    })?;
    entries.extend(batch.entries.iter().cloned());
    keep(&entries).map_err(Failed)?;

    // B's sign-in, approved for B's device alone.
    let Message::ConfirmCode { code } = expect(input)? else { return Err(Failed("the new machine sent no sign-in code".into())) };
    let workspace = client.verify_key()?.workspace;
    let expires_at = crate::clock::now() + APPROVAL_LIFETIME;
    let signature = sign_approval(signing, &code, b_device, &workspace, expires_at)?;
    client.approve_cli_authorization(&code, &b_device.to_string(), expires_at, &signature)?;

    let payload = pairing_payload::seal(&entries, &keys, next.generation(), &wrapped, &signing.public());
    send(output, &Message::Payload { payload: e2e::hex(&payload) })?;
    let Message::Joined { seq, name } = expect(input)? else { return Err(Failed("the new machine did not say it joined".into())) };
    if name != new.name || seq != next.head().seq {
        return Err(Failed("the new machine joined a list other than the one sent".into()));
    }
    // The enrolment is done: a line that is not an event is skipped, and
    // a channel that breaks now only ends the stream.
    loop {
        let mut line = String::new();
        match input.take(MAX_LINE).read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if let Some(Message::Event { text }) = Message::parse(&line) {
                    on_event(&printable(&text));
                }
            }
        }
    }
    Ok(Enrolled { device: new, seq })
}
