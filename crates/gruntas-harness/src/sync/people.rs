//! A workspace's people list as this device keeps it (the clusters spec,
//! R-CLU-1 to R-CLU-5, D5–D8): read and pinned, started at entry 0 by an
//! owner's or admin's device, joined once by an admin's code, re-signed
//! every 3 days, and judged stale after 7. The list and its verifier are
//! `gruntas_client::people_list`; the code is the device pairing's SPAKE2
//! under kind 2 (`pairing::PeerKind::WorkspaceMember`), through the
//! registry's invite mailbox (`gruntas_api::clusters`).
//!
//! **Pins.** A reader trusts a list only from a pin: the head this device
//! verified last (`people/pins.json` in gruntas's home), else the one the
//! person's own devices recorded in their sealed record (`people_pins`),
//! which only a device holding the user key can write. The device that
//! starts a list pins its own entry 0; a person who joins is handed the
//! pin by the admin's device, sealed under the code. No pin, no list: the
//! person reads as not joined yet, and a registry can never hand one over.
//!
//! **Signers' device lists.** Each entry is checked against its signer's
//! device list, which the registry serves (`member_device_list`) and the
//! list itself pins by root: one with another root verifies nothing.

use crate::sync::records::Registry;
use gruntas_api::Client;
use gruntas_api::clusters::Member;
use gruntas_api::sync::{Pairing, PairingStep};
use gruntas_client::assistant::{Fetched, PutError, RecordKind, RecordStore};
use gruntas_client::device_chain::{Chain, Head, Kind, SignedEntry as DeviceEntry};
use gruntas_client::e2e::{self, DeviceId, Label, SigningKey};
use gruntas_client::pairing::{
    Binding, Member as Bound, NewDevice, PairA, PairB, PairingCode, PeerKind,
};
use gruntas_client::pairing_join::Field;
use gruntas_client::people_list::{self, Change, PeopleList, Person, SignedEntry, Signer};
use gruntas_client::user_key::UserKeys;
use gruntas_client::workspace_invite::Welcome;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// This device, as the people list knows it.
pub struct Me<'a> {
    pub api: &'a Client,
    /// The person's verified device list.
    pub chain: &'a Chain,
    /// Its epoch, as the registry numbers it.
    pub epoch: u64,
    pub device: DeviceId,
    pub signing: &'a SigningKey,
    pub keys: &'a UserKeys,
    /// The registry's user id for the person.
    pub user: String,
    /// What the list calls them.
    pub name: String,
    /// gruntas's home, where the pins are kept.
    pub home: &'a Path,
}

/// Why something here did not happen: a code for scripts, words for a
/// person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub(crate) fn refused(code: &'static str, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
    }
}

fn api(e: gruntas_api::Error) -> Refused {
    // A share past Free's one (`project_share`), by the registry's code.
    let code = match e.code() {
        c if c == gruntas_api::projects::NEED_PRO => "need_pro",
        c if c == gruntas_api::projects::NEED_BUSINESS => "need_business",
        _ => "registry",
    };
    refused(code, super::announce::words(&e))
}

fn list(e: people_list::Refusal) -> Refused {
    refused("people_list_refused", e.message)
}

/// A pairing's failure, alike whatever check it was: the code is gone.
pub const PAIRING_FAILED: &str = "joining failed and the code is used up. Ask an admin for a new one: gruntas workspace invite <you>";

fn failed() -> Refused {
    refused("pairing_failed", PAIRING_FAILED)
}

/// A workspace's list as this device reads it.
// A list is read once per command; boxing it buys nothing here.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The registry holds no list for it yet.
    NoList,
    /// There is a list, and nothing here pins it: the person has not
    /// joined (or this device has not heard that they did).
    NotJoined,
    /// Verified from the pin up to the head the registry serves.
    Pinned(PeopleList),
}

// ------------------------------------------------------------------ pins

const PINS: &str = "people/pins.json";

fn pins_file(home: &Path) -> PathBuf {
    home.join(PINS)
}

fn head_json(h: Head) -> serde_json::Value {
    serde_json::json!({ "seq": h.seq, "hash": e2e::hex(&h.hash) })
}

fn head_of(v: &serde_json::Value) -> Option<Head> {
    Some(Head {
        seq: v.get("seq")?.as_u64()?,
        hash: e2e::unhex(v.get("hash")?.as_str()?)?.try_into().ok()?,
    })
}

fn pins_of(bytes: &[u8]) -> BTreeMap<String, Head> {
    let v: serde_json::Value = serde_json::from_slice(bytes).unwrap_or_default();
    v.get("pins")
        .and_then(|p| p.as_object())
        .map_or_else(BTreeMap::new, |m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), head_of(v)?)))
                .collect()
        })
}

fn pins_bytes(pins: &BTreeMap<String, Head>) -> Vec<u8> {
    let m: serde_json::Map<String, serde_json::Value> = pins
        .iter()
        .map(|(k, h)| (k.clone(), head_json(*h)))
        .collect();
    serde_json::to_vec(&serde_json::json!({ "pins": m })).expect("pins encode")
}

/// The workspaces this device pins a people list of.
pub fn pinned_workspaces(home: &Path) -> Vec<String> {
    std::fs::read(pins_file(home))
        .map(|b| pins_of(&b).into_keys().collect())
        .unwrap_or_default()
}

/// The workspaces this person pins a people list of: this device's, and
/// those their other devices recorded in their sealed pins, which this
/// device reads (and pins) without a code. The sealed ones are left out
/// when they can't be read.
pub fn workspaces(me: &Me) -> Vec<String> {
    let mut out = pinned_workspaces(me.home);
    if let Ok((sealed, _)) = sealed_pins(me) {
        out.extend(
            sealed
                .into_keys()
                .filter(|w| !out.contains(w))
                .collect::<Vec<_>>(),
        );
    }
    out
}

/// The head this device pinned for `ws`.
pub fn local_pin(home: &Path, ws: &str) -> Option<Head> {
    std::fs::read(pins_file(home))
        .ok()
        .and_then(|b| pins_of(&b).get(ws).copied())
}

fn save_local(home: &Path, ws: &str, head: Head) -> Result<(), Refused> {
    let path = pins_file(home);
    let mut pins = std::fs::read(&path)
        .map(|b| pins_of(&b))
        .unwrap_or_default();
    if pins.get(ws).is_some_and(|h| h.seq > head.seq) {
        return Ok(());
    }
    pins.insert(ws.to_owned(), head);
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("a parent"))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, pins_bytes(&pins))?;
        std::fs::rename(&tmp, &path)
    };
    write().map_err(|e| {
        refused(
            "pin_unsaved",
            format!(
                "the people list's pin could not be kept in {}: {e}",
                path.display()
            ),
        )
    })
}

/// The person's sealed pins, and the revision they are held at.
fn sealed_pins(me: &Me) -> Result<(BTreeMap<String, Head>, u64), Refused> {
    match Registry(me.api)
        .get(RecordKind::PeoplePins, 0)
        .map_err(|e| refused("registry", e.message))?
    {
        Fetched::Record(row) => {
            let plain =
                e2e::open_from_person(&row.sealed, Label::PeoplePins, me.user.as_bytes(), me.keys)
                    .map_err(|e| refused("pins_refused", e.0))?;
            Ok((pins_of(&plain), row.revision))
        }
        Fetched::Absent | Fetched::Unchanged => Ok((BTreeMap::new(), 0)),
    }
}

/// Records `head` for `ws` in the person's sealed pins, so their other
/// devices pin it without a code. A lost race reads the winner and tries
/// once more.
fn save_sealed(me: &Me, ws: &str, head: Head) -> Result<(), Refused> {
    for _ in 0..2 {
        let (mut pins, revision) = sealed_pins(me)?;
        if pins.get(ws).is_some_and(|h| h.seq >= head.seq) {
            return Ok(());
        }
        pins.insert(ws.to_owned(), head);
        let sealed = e2e::seal_to_person(
            me.keys,
            me.chain.generation(),
            Label::PeoplePins,
            me.user.as_bytes(),
            &pins_bytes(&pins),
        )
        .map_err(|e| refused("pins_refused", e.0))?;
        match Registry(me.api).put(RecordKind::PeoplePins, &sealed, revision + 1, revision) {
            Ok(_) => return Ok(()),
            Err(PutError::Conflict { .. }) => continue,
            Err(PutError::Refused(r)) => return Err(refused("registry", r.message)),
        }
    }
    Err(refused(
        "registry",
        "another machine kept moving the pins. Try again",
    ))
}

/// The pin for `ws`: this device's, else the person's sealed one.
pub fn pin(me: &Me, ws: &str) -> Result<Option<Head>, Refused> {
    if let Some(h) = local_pin(me.home, ws) {
        return Ok(Some(h));
    }
    Ok(sealed_pins(me)?.0.get(ws).copied())
}

// ------------------------------------------------------------- reading

/// The signers' device lists `entries` could need: this person's own, and
/// those of everyone the entries add, as the registry serves them. A list
/// whose root no entry names verifies nothing, so nothing here is trusted.
fn chains(me: &Me, ws: &str, entries: &[SignedEntry]) -> Vec<Chain> {
    let mut out = vec![me.chain.clone()];
    let users: Vec<String> = entries
        .iter()
        .filter_map(
            |e| match people_list::Entry::decode(&e.bytes).ok()?.change {
                Change::Start(p) | Change::Add(p) if p.root != me.chain.root() => Some(p.user),
                _ => None,
            },
        )
        .collect();
    for u in users {
        if let Some(c) = member_chain(me.api, ws, &u) {
            out.push(c);
        }
    }
    out
}

/// A member's device list as the registry serves it, verified from its own
/// entry 0: who it belongs to is for its root to say.
pub fn member_chain(api: &Client, ws: &str, user: &str) -> Option<Chain> {
    member_list(api, ws, user).ok().map(|(c, _)| c)
}

/// The most entries, and pages, of a co-member's device list read before
/// it is refused.
const MOST_DEVICE_ENTRIES: usize = 100_000;
const MOST_DEVICE_PAGES: usize = 1_000;

fn member_list(api: &Client, ws: &str, user: &str) -> Result<(Chain, u64), Refused> {
    let mut dl = api.member_device_list(ws, user, None).map_err(api_err)?;
    // Pages that go forward, each with entries, and only so many: a
    // registry paging in circles is refused, not followed.
    let (mut last, mut pages) = (None, 1);
    while let Some(after) = dl.next.take() {
        if last.is_some_and(|l| after <= l) {
            return Err(refused(
                "device_list_refused",
                "the registry paged their device list in circles",
            ));
        }
        pages += 1;
        if dl.entries.len() > MOST_DEVICE_ENTRIES || pages > MOST_DEVICE_PAGES {
            return Err(refused(
                "device_list_refused",
                "their device list is longer than gruntas reads",
            ));
        }
        last = Some(after);
        let page = api
            .member_device_list(ws, user, Some(after))
            .map_err(api_err)?;
        if page.epoch != dl.epoch {
            return Err(refused(
                "device_list_changed",
                "their device list was started over while it was read",
            ));
        }
        if page.entries.is_empty() {
            return Err(refused(
                "device_list_refused",
                "the registry served an empty page of their device list",
            ));
        }
        dl.entries.extend(page.entries);
        dl.next = page.next;
    }
    let entries = dl
        .entries
        .iter()
        .map(|e| {
            let (b, s) = (e2e::unhex(&e.entry), e2e::unhex(&e.signatures));
            b.zip(s)
                .and_then(|(b, s)| DeviceEntry::from_parts(b, &s).ok())
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| refused("device_list_refused", "their device list does not decode"))?;
    let chain = Chain::verify(&entries, None).map_err(|e| refused("device_list_refused", e.0))?;
    Ok((chain, dl.epoch))
}

fn api_err(e: gruntas_api::Error) -> Refused {
    api(e)
}

fn served(api: &Client, ws: &str) -> Result<Vec<SignedEntry>, Refused> {
    api.people_list(ws)
        .map_err(api_err)?
        .entries
        .into_iter()
        .map(|e| SignedEntry::from_parts(e.bytes, &e.signature).map_err(list))
        .collect()
}

/// `ws`'s list as this device reads it: verified from its pin, which moves
/// up to the head. A list that fails is refused whole — a rollback, a fork,
/// an entry the registry made up.
pub fn read(me: &Me, ws: &str) -> Result<State, Refused> {
    let entries = served(me.api, ws)?;
    let pin = pin(me, ws)?;
    if entries.is_empty() {
        // A list this person pinned never goes away: an empty one served
        // now is the registry rolling it back, and starting another would
        // sign a fork.
        if let Some(p) = pin {
            return Err(refused(
                "people_list_refused",
                format!(
                    "the server sends no people list, but this person pinned its entry {}. The server sent an old list",
                    p.seq
                ),
            ));
        }
        return Ok(State::NoList);
    }
    let Some(pin) = pin else {
        return Ok(State::NotJoined);
    };
    let l = PeopleList::verify(&entries, Some(pin), &chains(me, ws, &entries), ws).map_err(list)?;
    save_local(me.home, ws, l.head())?;
    Ok(State::Pinned(l))
}

/// This person as an entry names them.
fn me_person(me: &Me) -> Person {
    Person {
        root: me.chain.root(),
        epoch: me.epoch,
        device_seq: me.chain.head().seq,
        user: me.user.clone(),
        name: me.name.clone(),
    }
}

fn signer(me: &Me) -> Signer {
    Signer {
        root: me.chain.root(),
        device_seq: me.chain.head().seq,
        device: me.device,
    }
}

/// Opening `ws`, where the registry says this person is `role` (R-CLU-3):
/// with no list there yet, an owner's or admin's device signs entry 0,
/// naming only its own person, and pins it. Any other read is `read`'s.
pub fn open(me: &Me, ws: &str, role: &str, now: u64) -> Result<State, Refused> {
    match read(me, ws)? {
        State::NoList if matches!(role, "owner" | "admin") => {
            let (l, e) = PeopleList::start(ws, me_person(me), me.chain, me.device, me.signing, now)
                .map_err(list)?;
            me.api
                .append_people(ws, &[(&e.bytes, &e.signature)])
                .map_err(api_err)?;
            save_local(me.home, ws, l.head())?;
            save_sealed(me, ws, l.head())?;
            Ok(State::Pinned(l))
        }
        State::Pinned(l) => {
            // The person's other devices pin what this one does: a sealed
            // pin that lags (a write that failed at join) is caught up.
            let _ = save_sealed(me, ws, l.head());
            Ok(State::Pinned(l))
        }
        s => Ok(s),
    }
}

/// `change` signed by this device onto `l`, posted and pinned.
pub(crate) fn append(
    me: &Me,
    l: &PeopleList,
    change: Change,
    now: u64,
) -> Result<PeopleList, Refused> {
    append_all(me, l, vec![change], now)
}

/// `changes` signed by this device onto `l` in order, posted at once (all
/// or none) and pinned.
fn append_all(
    me: &Me,
    l: &PeopleList,
    changes: Vec<Change>,
    now: u64,
) -> Result<PeopleList, Refused> {
    let mut next = l.clone();
    let mut signed = Vec::with_capacity(changes.len());
    for change in changes {
        // Time is the signer's word and orders nothing, but a head dated
        // before the one it follows would read as staler than it is.
        let e = next
            .next_entry(change, signer(me), now.max(next.time()))
            .sign(me.signing)
            .map_err(list)?;
        next = next
            .extend(&e, std::slice::from_ref(me.chain))
            .map_err(list)?;
        signed.push(e);
    }
    let parts: Vec<(&[u8], &[u8])> = signed
        .iter()
        .map(|e| (&e.bytes[..], &e.signature[..]))
        .collect();
    me.api
        .append_people(l.workspace(), &parts)
        .map_err(api_err)?;
    save_local(me.home, l.workspace(), next.head())?;
    Ok(next)
}

pub(crate) fn pinned(me: &Me, ws: &str) -> Result<PeopleList, Refused> {
    match read(me, ws)? {
        State::Pinned(l) => Ok(l),
        State::NoList => Err(refused(
            "no_people_list",
            "this workspace has no people list yet. An owner's or admin's machine starts it when it opens the workspace",
        )),
        State::NotJoined => Err(not_joined()),
    }
}

fn not_joined() -> Refused {
    refused("not_joined", "not joined yet. Ask an admin for a code")
}

/// Re-signs the head when this person is an admin and it is
/// `REFRESH_EVERY` old (R-CLU-4); true when it did.
pub fn refresh_if_due(me: &Me, ws: &str, now: u64) -> Result<bool, Refused> {
    let l = match read(me, ws)? {
        State::Pinned(l) => l,
        _ => return Ok(false),
    };
    if !l.is_admin(&me.chain.root()) || now.saturating_sub(l.time()) < people_list::REFRESH_EVERY {
        return Ok(false);
    }
    append(me, &l, Change::Refresh, now)?;
    Ok(true)
}

/// Re-signs the head now, whatever its age: an admin's.
pub fn refresh(me: &Me, ws: &str, now: u64) -> Result<PeopleList, Refused> {
    let l = pinned(me, ws)?;
    append(me, &l, Change::Refresh, now)
}

/// Makes or unmakes `user` an admin (R-CLU-3a): the owner's alone, and the
/// last admin — the owner — is never unmade.
pub fn set_admin(me: &Me, ws: &str, user: &str, on: bool, now: u64) -> Result<PeopleList, Refused> {
    let l = pinned(me, ws)?;
    if l.owner() != &me.chain.root() {
        return Err(refused(
            "not_owner",
            "only the workspace's owner makes or unmakes an admin",
        ));
    }
    // By the list's own names, or the user id it holds: two people of one
    // name are told apart by their id, never picked between.
    // A user id names exactly one person and wins over any name.
    let by_id: Vec<&Person> = l.people().iter().filter(|p| p.user == user).collect();
    let matches = if by_id.is_empty() {
        l.people()
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case(user))
            .collect()
    } else {
        by_id
    };
    let root = match matches[..] {
        [one] => one.root,
        [] => {
            return Err(refused(
                "not_on_list",
                format!(
                    "no one on the people list is called {user}. Name them as gruntas workspace people shows them"
                ),
            ));
        }
        _ => {
            let ids: Vec<&str> = matches.iter().map(|p| p.user.as_str()).collect();
            return Err(refused(
                "ambiguous",
                format!(
                    "{} people on the list are called {user}. Name one by their user id: {}",
                    ids.len(),
                    ids.join(", ")
                ),
            ));
        }
    };
    if on == l.is_admin(&root) {
        return Ok(l);
    }
    if !on && (root == *l.owner() || l.admins().len() == 1) {
        return Err(refused(
            "last_admin",
            "the owner is always an admin, and the last admin can't be unmade",
        ));
    }
    append(
        me,
        &l,
        if on {
            Change::AdminOn(root)
        } else {
            Change::AdminOff(root)
        },
        now,
    )
}

/// The line a machine says while its list is stale, or None while fresh
/// (R-CLU-4, D8). `machine` is its name, `workspace` the workspace's.
pub fn stale_line(l: &PeopleList, now: u64, machine: &str, workspace: &str) -> Option<String> {
    l.stale(now).then(|| format!("{machine} hasn't heard from {workspace}'s people list in 7 days. It's taking only your work until it does."))
}

/// Whether a machine takes a teammate's work by its people list at `now`:
/// a list it pins and that is fresh. The refusal is what it says.
pub fn admit_teammates(
    state: &State,
    now: u64,
    machine: &str,
    workspace: &str,
) -> Result<(), String> {
    match state {
        State::Pinned(l) => stale_line(l, now, machine, workspace).map_or(Ok(()), Err),
        _ => Err(format!(
            "{machine} has no people list for {workspace}. It takes only your work"
        )),
    }
}

/// Whether this person may hand out a code from an agent's session
/// (`gruntas_invite`, R-CLU-21): only in a session someone is attending,
/// and only as an admin on the list this device pins.
pub fn may_invite(attended: bool, state: &State, me: &[u8; 32]) -> Result<(), Refused> {
    if !attended {
        return Err(refused(
            "unattended",
            "gruntas_invite works only in a session someone is attending. Run: gruntas workspace invite <email>",
        ));
    }
    match state {
        State::Pinned(l) if l.is_admin(me) => Ok(()),
        State::Pinned(_) => Err(refused(
            "not_an_admin",
            "you're not an admin on this workspace's people list. An admin invites",
        )),
        State::NotJoined => Err(not_joined()),
        State::NoList => Err(refused(
            "no_people_list",
            "this workspace has no people list yet",
        )),
    }
}

// ------------------------------------------------------- invite and join

/// How long a side waits for the other, and how often it looks.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub wait: Duration,
}

impl Default for Timing {
    /// Within the registry's ten minutes.
    fn default() -> Timing {
        Timing {
            poll: Duration::from_millis(500),
            wait: Duration::from_secs(10 * 60),
        }
    }
}

fn wait_for(api: &Client, id: &str, field: Field, timing: &Timing) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timing.wait;
    loop {
        let p: Pairing = api.show_invite_pairing(id).ok()?;
        if let Some(b) = field.blob(&p) {
            return Some(b);
        }
        if p.state == "dead" || Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(timing.poll);
    }
}

/// The admin's side (R-CLU-2): `invitee`, a member by the registry's word,
/// gets a code (`show` is handed it, to tell them), and once their device
/// has proved it holds the code and named its device list's root, this
/// device signs their add entry and seals them the pin. Returns the list
/// with them on it.
pub fn invite(
    me: &Me,
    ws: &str,
    invitee: &Member,
    show: impl FnOnce(&PairingCode),
    timing: &Timing,
    now: u64,
) -> Result<PeopleList, Refused> {
    invite_shown(me, ws, invitee, |code, _| show(code), timing, now)
}

/// `invite`, with `show` handed the invite pairing as well as its code: an
/// admin's running server relays the code to its person's other machines
/// under the pairing's id (`join_requests`).
pub fn invite_shown(
    me: &Me,
    ws: &str,
    invitee: &Member,
    show: impl FnOnce(&PairingCode, &Pairing),
    timing: &Timing,
    now: u64,
) -> Result<PeopleList, Refused> {
    let l = pinned(me, ws)?;
    if !l.is_admin(&me.chain.root()) {
        return Err(refused(
            "not_an_admin",
            "you're not an admin on this workspace's people list. An admin invites",
        ));
    }
    if invitee.user_id.is_empty() {
        return Err(refused(
            "not_signed_in",
            format!(
                "{} hasn't signed in to gruntas yet. Once they have, run this again",
                invitee.email
            ),
        ));
    }
    // On the list already: their code-holding device is handed the pin
    // again, and nothing changes. Under another root (a device list started
    // over) they are refused: replacing a person is never done on the
    // registry's word for who they are.
    let old = l
        .people()
        .iter()
        .find(|p| p.user == invitee.user_id)
        .map(|p| p.root);
    let a = PairA::invite(ws, &me.user, &invitee.user_id, me.device)
        .map_err(|e| refused("invalid", e.0))?;
    let pairing = me
        .api
        .open_invite_pairing(ws, &invitee.user_id)
        .map_err(api_err)?;
    show(a.code(), &pairing);
    let run = || -> Result<PeopleList, Refused> {
        let hello =
            wait_for(me.api, &pairing.id, Field::JoinerMessage, timing).ok_or_else(failed)?;
        let (a, spake) = a.receive_hello(&hello).map_err(|_| failed())?;
        me.api
            .invite_pairing_step(&pairing.id, PairingStep::Answer, &spake)
            .map_err(|_| failed())?;
        let confirm =
            wait_for(me.api, &pairing.id, Field::JoinerConfirmation, timing).ok_or_else(failed)?;
        let confirmed = a.receive_confirm(&confirm).map_err(|_| failed())?;
        let root = confirmed.member().ok_or_else(failed)?.root;
        // Their device list, by the root their code-holding device named:
        // its device must be on it, keys and all.
        let (chain, epoch) = member_list(me.api, ws, &invitee.user_id).map_err(|_| failed())?;
        let d = confirmed.device();
        let listed = chain
            .devices()
            .iter()
            .any(|x| x.device == d.device && x.signing == d.signing);
        if chain.root() != root || !listed {
            return Err(failed());
        }
        let name = if invitee.name.is_empty() {
            invitee.email.clone()
        } else {
            invitee.name.clone()
        };
        let person = Person {
            root,
            epoch,
            device_seq: chain.head().seq,
            user: invitee.user_id.clone(),
            name,
        };
        let l = pinned(me, ws)?;
        let next = match old {
            Some(r) if r == root => l,
            Some(_) => {
                return Err(refused(
                    "already_joined",
                    format!(
                        "{} is on the people list under another machine list. A person who started their machine list over can't join again yet",
                        invitee.name
                    ),
                ));
            }
            None if l.person(&root).is_some() => return Err(failed()),
            None => append(me, &l, Change::Add(person), now)?,
        };
        let welcome = Welcome {
            inviter: me.chain.root(),
            head: next.head(),
        };
        let (_, reply) = confirmed.approve(&welcome.encode()).map_err(|_| failed())?;
        me.api
            .invite_pairing_step(&pairing.id, PairingStep::Reply, &reply)
            .map_err(|_| failed())?;
        Ok(next)
    };
    run().inspect_err(|_| {
        let _ = me.api.end_invite_pairing(&pairing.id);
    })
}

/// A join that finished: the workspace, its name, and the list pinned.
#[derive(Debug, Clone)]
pub struct Joined {
    pub workspace: String,
    pub workspace_name: String,
    pub list: PeopleList,
}

/// The invitee's side (R-CLU-2): the one invite open for this person (in
/// `ws`, when they have several), run once with the code they typed, which
/// is spent by any failure. The admin's sealed reply carries the pin; the
/// list must verify to it with this person on it, added by that admin.
pub fn join(
    me: &Me,
    code: PairingCode,
    ws: Option<&str>,
    timing: &Timing,
) -> Result<Joined, Refused> {
    let open: Vec<_> = me
        .api
        .invite_pairings()
        .map_err(api_err)?
        .into_iter()
        .filter(|i| ws.is_none_or(|w| i.workspace == w))
        .collect();
    let inv = match open.as_slice() {
        [one] => one.clone(),
        [] => {
            return Err(refused(
                "no_invite",
                "no admin has a code open for you. Ask an admin to run: gruntas workspace invite <you>",
            ));
        }
        many => {
            let names: Vec<_> = many.iter().map(|i| i.workspace.as_str()).collect();
            return Err(refused(
                "several_invites",
                format!(
                    "codes are open for you in {}. Name one: gruntas workspace join --workspace <id>",
                    names.join(", ")
                ),
            ));
        }
    };
    let mine = me
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == me.device)
        .ok_or_else(|| refused("not_a_device", "this machine is not on your device list"))?;
    let a_device = DeviceId::parse(&inv.initiator_device.id).ok_or_else(failed)?;
    let binding = Binding {
        kind: PeerKind::WorkspaceMember,
        user_id: inv.inviter.clone(),
        a_device,
        b_device: me.device,
        b_kind: Kind::Device,
    };
    let bound = Bound {
        workspace: inv.workspace.clone(),
        invitee: me.user.clone(),
        root: me.chain.root(),
    };
    let new = NewDevice {
        kind: Kind::Device,
        device: mine.device,
        signing: mine.signing,
        name: mine.name.clone(),
        os: mine.os.clone(),
    };
    let id = inv.id.clone();
    let run = || -> Result<Joined, Refused> {
        let (b, hello) = PairB::join_workspace(binding, bound, code, new).map_err(|_| failed())?;
        me.api
            .invite_pairing_step(&id, PairingStep::Join, &hello)
            .map_err(|_| failed())?;
        let spake = wait_for(me.api, &id, Field::InitiatorMessage, timing).ok_or_else(failed)?;
        let (b, confirm) = b.receive_spake(&spake).map_err(|_| failed())?;
        me.api
            .invite_pairing_step(&id, PairingStep::Confirmation, &confirm)
            .map_err(|_| failed())?;
        let reply = wait_for(me.api, &id, Field::SealedReply, timing).ok_or_else(failed)?;
        let received = b.receive_reply(&reply).map_err(|_| failed())?;
        let welcome = Welcome::decode(received.payload()).ok_or_else(failed)?;
        let entries = served(me.api, &inv.workspace).map_err(|_| failed())?;
        let l = PeopleList::verify(
            &entries,
            Some(welcome.head),
            &chains(me, &inv.workspace, &entries),
            &inv.workspace,
        )
        .map_err(|_| failed())?;
        if l.person(&me.chain.root()).is_none()
            || !l.is_admin(&welcome.inviter)
            || l.person(&welcome.inviter)
                .is_none_or(|p| p.user != inv.inviter)
        {
            return Err(failed());
        }
        save_local(me.home, &inv.workspace, l.head())?;
        // This device is pinned. A sealed write that fails now is made
        // again by `open` (every command here, and the daemon hourly).
        let _ = save_sealed(me, &inv.workspace, l.head());
        let (_, ack) = received.acknowledge();
        // The list is pinned whether or not the ack lands.
        let _ = me
            .api
            .invite_pairing_step(&id, PairingStep::Acknowledgement, &ack);
        Ok(Joined {
            workspace: inv.workspace.clone(),
            workspace_name: inv.workspace_name.clone(),
            list: l,
        })
    };
    run().inspect_err(|_| {
        let _ = me.api.end_invite_pairing(&id);
    })
}

/// What a running daemon does for the workspace its key belongs to
/// (R-CLU-3, R-CLU-4): opens it — entry 0, when there is no list and the
/// registry says this person is its owner or an admin — and re-signs the
/// head once it is `REFRESH_EVERY` old, when the list makes them an admin.
/// True when it signed anything.
pub fn keep(
    home: &Path,
    api: &Client,
    chain: &Chain,
    keys: &UserKeys,
    device: DeviceId,
    now: u64,
) -> Result<bool, Refused> {
    let signing = gruntas_client::keystore::Keystore::new(home)
        .signing_key()
        .map_err(|e| refused("keys_unreadable", e))?;
    let key = api.verify_key().map_err(api_err)?;
    let members = api.members(&key.workspace).map_err(api_err)?;
    let m = members.iter().find(|m| m.user_id == key.user_id);
    let role = m.map_or("", |m| m.role.as_str());
    let name = m
        .map(|m| m.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| key.email.clone());
    let epoch = api.device_list(None).map_err(api_err)?.epoch;
    let me = Me {
        api,
        chain,
        epoch,
        device,
        signing: &signing,
        keys,
        user: key.user_id.clone(),
        name,
        home,
    };
    let before = local_pin(home, &key.workspace);
    if let State::Pinned(l) = open(&me, &key.workspace, role, now)?
        && before.is_none()
        && l.head().seq == 0
    {
        return Ok(true);
    }
    refresh_if_due(&me, &key.workspace, now)
}

// --------------------------------------------------------------- people

/// One row of `gruntas workspace people` (R-CLU-5).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub name: String,
    pub user: String,
    /// On the pinned list.
    pub joined: bool,
    pub admin: bool,
    pub owner: bool,
    /// The named clusters they are in.
    pub clusters: Vec<String>,
}

/// The pinned list's people, then every member by the registry's word who
/// is not on it: not joined yet.
pub fn rows(l: Option<&PeopleList>, members: &[Member]) -> Vec<Row> {
    let mut out: Vec<Row> = l.map_or_else(Vec::new, |l| {
        l.people()
            .iter()
            .map(|p| Row {
                name: p.name.clone(),
                user: p.user.clone(),
                joined: true,
                admin: l.is_admin(&p.root),
                owner: l.owner() == &p.root,
                clusters: l
                    .clusters()
                    .iter()
                    .filter(|c| c.people.contains(&p.root))
                    .map(|c| c.name.clone())
                    .collect(),
            })
            .collect()
    });
    for m in members {
        if !out
            .iter()
            .any(|r| !m.user_id.is_empty() && r.user == m.user_id)
        {
            out.push(Row {
                name: if m.name.is_empty() {
                    m.email.clone()
                } else {
                    m.name.clone()
                },
                user: m.user_id.clone(),
                joined: false,
                admin: false,
                owner: false,
                clusters: Vec::new(),
            });
        }
    }
    out
}

/// What a row says of someone who has not joined.
pub const NOT_JOINED: &str = "not joined yet. Ask an admin for a code";

/// The copy an admin reads with the code (R-CLU-2, D7).
pub fn invite_line(who: &str, code: &PairingCode, workspace: &str) -> String {
    format!(
        "Tell {who} this code: {code} (10 minutes). Admins of {workspace} decide who's on this list."
    )
}

/// The copy the invitee reads once in (R-CLU-2): `machines` is how many
/// teammates' shared machines this device can see, when it knows.
pub fn joined_lines(workspace: &str, machines: Option<usize>) -> [String; 2] {
    let first = match machines {
        Some(n) => format!(
            "You're in {workspace}. Your agents can now use {n} teammates' machines when yours are busy."
        ),
        None => format!(
            "You're in {workspace}. Your agents can now use teammates' machines when yours are busy."
        ),
    };
    [
        first,
        "See them: gruntas machines · Share yours: gruntas cluster join default".into(),
    ]
}
