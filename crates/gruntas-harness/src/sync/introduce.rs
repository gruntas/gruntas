//! A new machine's pairing request, answered by this host (R-EASE-5,
//! R-EASE-6, D6; canon, engineering/devices.md → Adding a device). A machine
//! the person signed in on, with no device keys, asks the registry for a
//! pairing; each host reads the request in its presence refresh
//! (`announce`), and one of them opens the pairing and shows the code. The
//! registry's one-pairing-per-person rule decides which: the others'
//! `open_pairing` is `pairing_open`, and they leave it be.
//!
//! **The roles are today's** (`gruntas machines add`, `gruntas sync join`): this
//! host is A. It makes the code, opens the pairing, and runs A's side of
//! the SPAKE2 exchange, never B's. A request carries no keys and opens
//! nothing: its name and OS are self-asserted hints the registry sees. They
//! are shown beside the code only once they pass the list's rules — the
//! length and refused-character rules (`pairing_code::fits`) — and a
//! request that fails them opens nothing and is shown nowhere. A name that
//! reads like a listed device's is no refusal: the new machine is signed on
//! with a suffix, `-2`, `-3`… (Onboarding A's D4, `enrol::final_name`). Only a listed device opens one: the
//! host's device list is read again, current and verified, before anything
//! is opened.
//!
//! **The code is the consent** (the onboarding spec, D5, R-ONB-13). For a
//! machine, nothing is asked here: the person read the code beside the
//! name and typed it on the new machine. Once the typed code's
//! confirmation checks, the name and OS the confirmation's MAC covers must
//! be exactly the ones shown; any other aborts, saying why here (the new
//! machine sees only that the pairing failed), and adds nothing. A wrong
//! code ends the pairing and adds nothing; the new machine asks again with
//! a new request, which opens a new pairing with a new code. Only a
//! machine is added this way: a browser is added by a person at a terminal
//! (`gruntas machines add`), which still asks.
//!
//! **Once, and one at a time.** A request id is taken up once, however
//! many refreshes carry it. One pairing is open at a time (the person has
//! one at the registry); a second request is taken up after the first is
//! over, which it waits for in the refreshes that carry it. A pairing that
//! fails — a wrong code, a no, a lapse — is over: the new machine asks
//! again.
//!
//! **The code goes to the person's machines alone** (the onboarding spec,
//! D6, R-ONB-14). Once the pairing is open, this host notifies its code on
//! the desktop (`desktop`), and relays it to each other machine on its
//! verified chain as a record sealed to that machine and signed by this one
//! (`gruntas_client::pairing_code`); never a browser, the recovery device,
//! or anything a listing names. Those machines open each record that
//! reaches them in their presence refresh (`deliver_codes`), check it
//! against their own verified chain, and notify it once.
//!
//! As `devices add` does, once the reply, which carries the user key, has
//! gone out, the new machine's `add` entry is posted whether or not it
//! acknowledges, so a machine that may hold the key is on the list, where
//! it can be removed.

use super::announce::words;
use gruntas_api::sync::{DeliveredPairingCode, DeliveredPairingRequest, ListPost, PairingStep};
use gruntas_api::{Client, Error};
use gruntas_client::device_chain::{Change, Kind, SignedEntry, Subject, refused_in_name};
use gruntas_client::e2e::{self, DeviceId, DeviceKey, SigningKey};
use gruntas_client::enrol;
use gruntas_client::pairing::{PairA, PeerKind};
use gruntas_client::pairing_code::{self, Notice};
use gruntas_client::pairing_join::Field;
use gruntas_client::pairing_payload;
use gruntas_client::protocol::{OfferStage, PairingOffer};
use gruntas_client::store::joined::{By, How};
use gruntas_client::user_key::UserKeys;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many request ids taken up are remembered.
const KEEP: usize = 256;

/// How long a finished offer (`added`, `failed`) is still told to a client
/// that asks.
const RESULT_KEPT: Duration = Duration::from_secs(60);

/// What one introduction is made with: the person's keys, the verified and
/// current device list, this device, its signing key and its signed client.
pub struct Introducer {
    pub api: Arc<Client>,
    pub keys: UserKeys,
    pub chain: gruntas_client::device_chain::Chain,
    /// The list's entries as served, which `chain` was verified from.
    pub entries: Vec<SignedEntry>,
    pub device: DeviceId,
    /// This device's X25519 key, which a relayed code is sealed to.
    pub key: DeviceKey,
    pub signing: SigningKey,
    /// Keeps the list with the new entry on its end as this machine's pin,
    /// once it is posted (`Keystore::save_device_list`); None keeps none.
    pub keep: Option<Keep>,
    /// gruntas's home, where lock mode is kept (`add_link::FILE`): the
    /// reply that adds a machine carries the lock records held there
    /// (`add_link::carried`, D9). None, a test's, carries none.
    pub home: Option<std::path::PathBuf>,
}

/// Saves a device list. Errors are said, never fatal: the next read of the
/// list takes the pin up.
pub type Keep = Box<dyn Fn(&[SignedEntry]) -> Result<(), String> + Send + Sync>;

/// Builds an `Introducer`, the list brought up to date from the registry
/// first. Blocking. Errors are `(code, message)`.
pub type Build = Box<dyn Fn() -> Result<Introducer, (String, String)> + Send + Sync>;

/// How often the pairing is read, and how long this host waits in all: the
/// registry's ten minutes. A test makes both short.
#[derive(Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub wait: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            poll: Duration::from_millis(500),
            wait: Duration::from_secs(10 * 60),
        }
    }
}

/// The pairings this host opens for new machines, shared by its publisher
/// (which delivers the requests) and its daemon (which tells clients the
/// offer and takes the answer).
pub struct Introductions {
    pub(super) build: Build,
    pub(super) timing: Timing,
    pub(super) notify: Notify,
    state: Mutex<State>,
    /// The adds by link under way and taken up (`add_link`).
    pub(super) adds: Mutex<super::add_link::Adds>,
}

#[derive(Default)]
struct State {
    /// Request ids taken up, oldest first.
    handled: VecDeque<String>,
    busy: bool,
    offer: Option<PairingOffer>,
    /// When a finished offer stops being told.
    over: Option<Instant>,
    /// The request that failed before a pairing was opened, which a
    /// registry's blip may cause, and how many times; and when the next try
    /// is due.
    retrying: Option<(String, u8)>,
    retry_at: Option<Instant>,
    /// The pairings whose relayed code was shown, so a record replayed is
    /// not shown again by this running host.
    relayed: VecDeque<String>,
    /// The records already shown, as relayed: the registry delivers one on
    /// every refresh until it lapses, and each is opened once.
    records: VecDeque<String>,
    /// A record is being opened: one at a time.
    opening: bool,
}

/// Shows a line on the desktop: `desktop`, or a test's seam.
pub type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// The platform's notifier: `notify-send` on Linux, the notification
/// centre on macOS, nothing where there is none. The line is an argument,
/// never a shell's or a script's text. Blocking, briefly.
pub fn desktop(line: &str) {
    let mut c = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("osascript");
        c.args([
            "-e",
            "on run argv",
            "-e",
            "display notification (item 1 of argv) with title \"gruntas\"",
            "-e",
            "end run",
            line,
        ]);
        c
    } else if cfg!(unix) {
        let mut c = std::process::Command::new("notify-send");
        c.arg(line);
        c
    } else {
        return;
    };
    let _ = c
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The name or OS a new machine's request gave, if it may be shown: and
/// never one a notifier would read as an option.
fn hint(s: &str, max: usize) -> Option<String> {
    (pairing_code::fits(s, max) && !s.starts_with('-')).then(|| s.to_string())
}

/// The name and OS a request is shown under, beside the code: both pass the
/// length and refused-character rules. None: the request is shown nowhere
/// and opens nothing.
fn shown(request: &DeliveredPairingRequest) -> Option<(String, String)> {
    let name = hint(&request.name, gruntas_client::pairing::MAX_NAME)?;
    let os = hint(&request.os, gruntas_client::pairing::MAX_OS)?;
    Some((name, os))
}

/// Why a pairing stopped before the reply: `Said` is also notified, since
/// the person watching the code needs to know it was not their machine.
pub(super) enum Stopped {
    Quiet(String),
    Said(String),
}

/// How a run ended.
enum Over {
    Added(String, String),
    Failed(String),
    /// Another host has the pairing open: nothing was made here.
    Elsewhere,
    /// It failed before a pairing was opened, for a reason that may pass.
    Retry(String),
}

/// How long before a request is tried again after another host had the
/// pairing, or this one failed before opening one; and how many tries.
const RETRY_AFTER: Duration = Duration::from_secs(30);
const TRIES: u8 = 3;

impl Introductions {
    pub fn new(build: Build) -> Arc<Introductions> {
        Introductions::notifying(build, Timing::default(), Box::new(desktop))
    }

    /// A test's: its own timing, and no desktop notification.
    pub fn with_timing(build: Build, timing: Timing) -> Arc<Introductions> {
        Introductions::notifying(build, timing, Box::new(|_| {}))
    }

    /// With `notify` in place of the desktop's notifier.
    pub fn notifying(build: Build, timing: Timing, notify: Notify) -> Arc<Introductions> {
        Arc::new(Introductions {
            build,
            timing,
            notify,
            state: Mutex::default(),
            adds: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The requests a presence refresh carried: the first not taken up
    /// starts a pairing on a thread of its own, unless one is under way.
    pub fn deliver(self: &Arc<Self>, requests: &[DeliveredPairingRequest]) {
        let id = {
            let mut s = self.lock();
            if s.busy || s.retry_at.is_some_and(|at| Instant::now() < at) {
                return;
            }
            let Some(r) = requests
                .iter()
                .find(|r| !r.id.is_empty() && !s.handled.contains(&r.id))
            else {
                return;
            };
            s.busy = true;
            s.offer = None;
            s.over = None;
            r.clone()
        };
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name("gruntas-introduce".into())
            .spawn(move || this.run(&id));
        if let Err(e) = spawned {
            eprintln!(
                "gruntas: a new machine asked for a pairing, and no thread could answer it: {e}"
            );
            self.lock().busy = false;
        }
    }

    /// The offer to tell a client: the code with the name and OS it is
    /// shown beside, or how it ended for a minute.
    pub fn offer(&self) -> Option<PairingOffer> {
        let mut s = self.lock();
        if s.over.is_some_and(|at| at.elapsed() > RESULT_KEPT) {
            s.offer = None;
            s.over = None;
        }
        s.offer.clone()
    }

    /// An answer to a question about `pairing`: always refused, since none
    /// is asked any more — the code is the consent (D5). The daemon's
    /// `PairingAnswer` frame stays, and is answered so.
    pub fn answer(&self, _pairing: &str, _yes: bool) -> bool {
        false
    }

    fn set(&self, offer: PairingOffer) {
        self.lock().offer = Some(offer);
    }

    /// The pairing codes a presence refresh carried, each opened and checked
    /// on a thread of its own and notified once: sealed to this device,
    /// signed by another machine on its verified chain, and before its
    /// expiry. Anything else — the registry's forgery, a replay, a record
    /// for another device — is dropped unseen.
    pub fn deliver_codes(self: &Arc<Self>, codes: &[DeliveredPairingCode]) {
        let records: Vec<String> = {
            let mut s = self.lock();
            if s.opening {
                return;
            }
            // Nothing longer than a record `seal` makes is even looked at.
            let fresh: Vec<String> = codes
                .iter()
                .filter(|c| {
                    c.sealed.len() <= 2 * pairing_code::MAX_RECORD && !s.records.contains(&c.sealed)
                })
                .map(|c| c.sealed.clone())
                .take(4)
                .collect();
            if fresh.is_empty() {
                return;
            }
            s.opening = true;
            fresh
        };
        /// Clears `opening` however the batch ends.
        struct Opened(Arc<Introductions>);
        impl Drop for Opened {
            fn drop(&mut self) {
                self.0.lock().opening = false;
            }
        }
        let opened = Opened(self.clone());
        let _ = std::thread::Builder::new()
            .name("gruntas-pairing-code".into())
            .spawn(move || opened.0.open_codes(&records));
    }

    fn open_codes(&self, records: &[String]) {
        // A list that could not be read, or a record refused (a clock behind,
        // a list not yet caught up), is tried again at the next refresh.
        let Ok(i) = (self.build)() else { return };
        for (hex, record) in records.iter().filter_map(|r| e2e::unhex(r).map(|b| (r, b))) {
            // A new machine's code, or a teammate's an admin's machine of
            // this person's opened (`join_requests`).
            let Ok(notice) = pairing_code::open_relayed(&record, &i.key, &i.chain, now()) else {
                continue;
            };
            {
                let mut s = self.lock();
                s.records.push_back(hex.clone());
                while s.records.len() > KEEP {
                    s.records.pop_front();
                }
                if s.relayed.iter().any(|p| p == notice.pairing()) {
                    continue;
                }
                s.relayed.push_back(notice.pairing().to_string());
                while s.relayed.len() > KEEP {
                    s.relayed.pop_front();
                }
            }
            (self.notify)(&notice.line());
        }
    }

    /// Notifies the code of the pairing just opened here, and relays it,
    /// sealed and signed, to the person's other machines on the verified
    /// chain. A relay that fails costs only their notification.
    fn show_code(
        &self,
        i: &Introducer,
        (name, os): (&str, &str),
        pairing: &gruntas_api::sync::Pairing,
        code: &str,
    ) {
        let expires_at = pairing
            .expires_at
            .parse::<jiff::Timestamp>()
            .ok()
            .and_then(|t| u64::try_from(t.as_second()).ok())
            .filter(|&t| t > now())
            .unwrap_or_else(|| now() + 10 * 60);
        let notice = Notice {
            pairing: pairing.id.clone(),
            name: name.into(),
            os: os.into(),
            code: code.to_string(),
            expires_at,
        };
        (self.notify)(&notice.line());
        let records: Vec<(String, Vec<u8>)> = pairing_code::recipients(&i.chain, i.device)
            .iter()
            .filter_map(|to| {
                pairing_code::seal(&notice, (i.device, &i.signing), to)
                    .ok()
                    .map(|r| (to.id().to_string(), r))
            })
            .collect();
        if records.is_empty() {
            return;
        }
        if let Err(e) = i.api.relay_pairing_code(&pairing.id, &records) {
            eprintln!(
                "gruntas: the pairing code could not be relayed to your other machines: {}",
                words(&e)
            );
        }
    }

    fn run(&self, request: &DeliveredPairingRequest) {
        let id = request.id.as_str();
        // A panic is a failure, not a host that never opens another.
        let over = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.drive(request)))
            .unwrap_or_else(|_| {
                Over::Failed("this machine could not answer: the pairing code panicked".into())
            });
        let mut s = self.lock();
        s.busy = false;
        // Nothing was made, or not yet: the request is delivered again until
        // a pairing opens for it or it lapses, after a pause.
        let over = match over {
            Over::Retry(why) => {
                let tried = match &s.retrying {
                    Some((again, n)) if again == id => n + 1,
                    _ => 1,
                };
                s.retrying = Some((id.to_string(), tried));
                if tried < TRIES {
                    Over::Elsewhere
                } else {
                    Over::Failed(why)
                }
            }
            other => {
                s.retrying = None;
                other
            }
        };
        s.retry_at = matches!(over, Over::Elsewhere).then(|| Instant::now() + RETRY_AFTER);
        s.offer = match over {
            Over::Elsewhere | Over::Retry(_) => None,
            Over::Added(name, os) => Some(PairingOffer {
                pairing: String::new(),
                code: String::new(),
                stage: OfferStage::Added,
                note: format!("Added '{name}' ({os})."),
                name,
                os,
            }),
            Over::Failed(note) => Some(PairingOffer {
                pairing: String::new(),
                code: String::new(),
                stage: OfferStage::Failed,
                name: String::new(),
                os: String::new(),
                note,
            }),
        };
        if s.offer.is_some() {
            // Taken up, whatever came of it.
            s.over = Some(Instant::now());
            s.handled.push_back(id.to_string());
            while s.handled.len() > KEEP {
                s.handled.pop_front();
            }
        }
    }

    /// A's whole side, as `gruntas machines add` runs it.
    fn drive(&self, request: &DeliveredPairingRequest) -> Over {
        let failed = |why: String| Over::Failed(why);
        let i = match (self.build)() {
            Ok(i) => i,
            Err((code, message)) => {
                return Over::Retry(format!(
                    "this machine could not open a pairing: {message} ({code})"
                ));
            }
        };
        // Only a listed device opens a pairing.
        if !i
            .chain
            .devices()
            .iter()
            .any(|d| d.id() == i.device && d.kind == Kind::Device)
        {
            return failed(
                "this machine is not on your device list, so it cannot add another".into(),
            );
        }
        let user = match i.api.verify_key() {
            Ok(k) => k.user_id,
            Err(e) => {
                return Over::Retry(format!(
                    "this machine could not read your account: {}",
                    words(&e)
                ));
            }
        };
        // A request whose name or OS cannot be shown safely is never shown,
        // and nothing is opened for it.
        let Some((name, os)) = shown(request) else {
            return failed("A new machine asked to join under a name or OS that cannot be shown safely, so nothing was opened.".into());
        };
        let a = match PairA::new(PeerKind::SamePersonDevice, user, i.device) {
            Ok(a) => a,
            Err(e) => return failed(format!("the pairing could not start: {}", e.0)),
        };
        let opened = match i.api.open_pairing() {
            Ok(p) => p,
            Err(e) if e.code() == "pairing_open" => return Over::Elsewhere,
            Err(e) => {
                return Over::Retry(format!("the pairing could not be opened: {}", words(&e)));
            }
        };
        self.set(PairingOffer {
            pairing: opened.id.clone(),
            code: a.code().to_string(),
            stage: OfferStage::Waiting,
            name: name.clone(),
            os: os.clone(),
            note: String::new(),
        });
        // Shown and relayed as a courtesy: a name or id that cannot be sealed
        // is an error `seal` returns (`pairing_code::fits`), never a panic.
        self.show_code(&i, (&name, &os), &opened, &a.code().to_string());
        // Up to the reply, anything that goes wrong ends the pairing on the
        // registry too, so the new machine hears it at once, and adds nothing.
        // A panic in it is a failure like any other, so the pairing is ended.
        let sealed = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.seal_reply(&i, &opened.id, a, (&name, &os))
        }))
        .unwrap_or_else(|_| {
            Err(Stopped::Quiet(
                "Something went wrong, so nothing was added.".into(),
            ))
        }) {
            Ok(s) => s,
            Err(stopped) => {
                let _ = i.api.end_pairing();
                return failed(match stopped {
                    Stopped::Quiet(why) => why,
                    // Said where the person is looking: the notification
                    // that showed the code.
                    Stopped::Said(why) => {
                        (self.notify)(&why);
                        why
                    }
                });
            }
        };
        // The reply went out with the user key in it: from here on the entry
        // is posted whatever the new machine does, so one that may hold the
        // key is listed.
        let acked = self
            .wait_for(&i.api, &opened.id, Field::JoinerAck)
            .and_then(|ack| {
                sealed
                    .await_ack
                    .receive_ack(&ack)
                    .map_err(|_| "the new machine's acknowledgement did not check".to_string())
            });
        if acked.is_err() {
            let _ = i.api.end_pairing();
        }
        let posted = post_add(&i.api, &sealed.batch);
        // Posted, so this machine's pin takes it up, as `devices add` does.
        if posted.is_ok()
            && let Some(Err(e)) = i.keep.as_ref().map(|k| k(&sealed.entries))
        {
            eprintln!("gruntas: the device list could not be kept after adding a machine: {e}");
        }
        // Announced on every machine (R-ONB-32): how, beside the entry. Who
        // typed the code is the new machine's to know, not this one's.
        if posted.is_ok()
            && let Err(e) = super::joins::announce(
                &i.api,
                &i.keys,
                &i.chain,
                i.device,
                &i.signing,
                sealed.added,
                How::Code,
                By::Unknown,
            )
        {
            eprintln!(
                "gruntas: the new machine's announcement could not be written; your machines say it joined, how unknown: {e}"
            );
        }
        let (name, os) = (sealed.name, sealed.os);
        match (acked, posted) {
            (Ok(_), Ok(())) => Over::Added(name, os),
            (Err(_), Ok(())) => failed(format!(
                "'{name}' was sent your key but never confirmed it. It is on your devices so you can take it off and rotate your key away from it: gruntas machines remove '{name}'"
            )),
            (_, Err(e)) => failed(format!(
                "'{name}' was sent your key, but it could not be added to your list ({}). It may hold your key without being listed. Run gruntas machines to check, then remove it to change your key.",
                e.code()
            )),
        }
    }

    /// From the hello to the reply: the new machine's confirmation checked,
    /// its name and OS held to the ones shown beside the code, then the
    /// reply sealed and sent. Nothing is asked: the code was the consent.
    fn seal_reply(
        &self,
        i: &Introducer,
        id: &str,
        a: PairA,
        (shown_name, shown_os): (&str, &str),
    ) -> Result<Sealed, Stopped> {
        let quiet = |why: String| Stopped::Quiet(why);
        let ended = |e: Option<Error>| {
            format!(
                "the pairing ended before the new machine was added{}; nothing was added",
                e.map(|e| format!(" ({})", e.code())).unwrap_or_default()
            )
        };
        let hello = self
            .wait_for(&i.api, id, Field::JoinerMessage)
            .map_err(quiet)?;
        let (await_confirm, spake) = a.receive_hello(&hello).map_err(|_| quiet(ended(None)))?;
        a_step(
            &i.api,
            id,
            PairingStep::Answer,
            Field::InitiatorMessage,
            &spake,
        )
        .map_err(|e| quiet(ended(Some(e))))?;
        let confirmation = self
            .wait_for(&i.api, id, Field::JoinerConfirmation)
            .map_err(quiet)?;
        // A wrong code fails here: the pairing ends, and nothing is added.
        let confirmed = await_confirm.receive_confirm(&confirmation).map_err(|_| quiet("The new machine's confirmation did not check, so nothing was added. The code was wrong, or someone else tried it.".to_string()))?;
        let new = confirmed.device();
        // The name and OS the confirmation's MAC covers are the new
        // machine's own: anything but the ones shown beside the code means
        // the code was typed somewhere else than the person was told.
        if new.kind == Kind::Device && (new.name != shown_name || new.os != shown_os) {
            return Err(Stopped::Said(format!(
                "Pairing stopped: the machine that typed the code isn't '{shown_name} ({shown_os})'. Nothing was added."
            )));
        }
        sign_on(i, id, confirmed)
    }
}

/// The new machine whose confirmation checked, signed on: its entry under
/// its final name, the reply sealed with the list and the user key wrapped
/// to it, and sent. Nothing is posted yet.
pub(super) fn sign_on(
    i: &Introducer,
    id: &str,
    confirmed: gruntas_client::pairing::Confirmed,
) -> Result<Sealed, Stopped> {
    let quiet = |why: String| Stopped::Quiet(why);
    let ended = |e: Option<Error>| {
        format!(
            "the pairing ended before the new machine was added{}; nothing was added",
            e.map(|e| format!(" ({})", e.code())).unwrap_or_default()
        )
    };
    let new = confirmed.device().clone();
    // The daemon's offer is to a machine that signed in, which pairs by
    // v1; a browser is added by a person at a terminal (`machines add`).
    if new.kind != Kind::Device {
        return Err(quiet(
            "That is not a machine, so nothing was added. Add a client with gruntas machines add."
                .into(),
        ));
    }
    // Checked on the request already, and again on what the MAC covers.
    if new.name.chars().chain(new.os.chars()).any(refused_in_name) {
        return Err(quiet("The new machine's name or OS cannot be shown safely, so nothing was added. Rename it, then run gruntas on it again.".into()));
    }
    // A name a removal command would read as a flag, or that names another
    // machine once trimmed, is never listed.
    if new.name.starts_with('-') || new.name.trim() != new.name {
        return Err(quiet("the new machine's name starts with - or a space, or ends with one, so no command could name it; nothing was added. Rename the new machine, then run gruntas on it again".into()));
    }
    // A name that reads like a listed one's is signed on with a suffix
    // (D4), which the new machine's own check takes.
    let listed: Vec<(DeviceId, String)> = i
        .chain
        .devices()
        .iter()
        .map(|d| (d.id(), d.name.clone()))
        .collect();
    let listed_as = enrol::final_name(new.kind, &new.name, new.id(), &listed).ok_or_else(|| {
        quiet(
            "The new machine's name is too like a hundred on your list, so nothing was added."
                .into(),
        )
    })?;
    let (name, os) = (printable(&listed_as), printable(&new.os));
    let subject = Subject {
        kind: new.kind,
        name: listed_as,
        os: new.os.clone(),
        device: new.device,
        signing: new.signing,
    };
    let (next, batch) = i
        .chain
        .batch(
            i.keys.newest(),
            vec![Change::Add(subject)],
            i.device,
            &i.signing,
            now(),
        )
        .map_err(|e| quiet(e.0))?;
    let wrapped = batch
        .wraps
        .iter()
        .find(|(d, _)| *d == new.id())
        .map(|(_, w)| w.clone())
        .ok_or_else(|| quiet("the new machine's entry carried no wrap for it".into()))?;
    // The entries the verified chain was built from, with the new one.
    let mut all = i.entries.clone();
    all.extend(batch.entries.iter().cloned());
    // A machine only (above): no account to show, and no restore blob to
    // seal. Lock mode travels as the records held here, so the new machine
    // is locked from its first start (D9): on a relayed code's pairing,
    // which lock mode allows, and on an add by link too, which it refuses
    // (`add_link::judge`, judged again just before), so that carries
    // whatever the two ever disagree on. Held to the person the pairing
    // bound; a carry that would not lock the new machine while this one is
    // locked refuses the add.
    let locks = match &i.home {
        Some(home) => {
            let w = super::add_link::Writer {
                api: &i.api,
                person: &confirmed.binding().user_id,
                keys: &i.keys,
                chain: &next,
                device: i.device,
                signing: &i.signing,
            };
            super::add_link::carried(&w, home).map_err(quiet)?
        }
        None => Vec::new(),
    };
    let bytes = pairing_payload::seal(
        &all,
        &i.keys,
        next.generation(),
        &wrapped,
        &i.signing.public(),
        None,
        false,
        &locks,
    );
    let (await_ack, reply) = confirmed.approve(&bytes).map_err(|_| quiet(ended(None)))?;
    send_reply(&i.api, id, &reply).map_err(|e| quiet(ended(Some(e))))?;
    let added = next
        .devices()
        .iter()
        .find(|d| d.id() == new.id())
        .map_or(0, |d| d.added);
    Ok(Sealed {
        batch,
        entries: all,
        await_ack,
        name,
        os,
        added: (new.id(), added),
    })
}

impl Introductions {
    /// The pairing read until `field` has arrived. A pairing that ended, or
    /// the window closing, is the failure. This side holds no guess, so a
    /// read the network lost is only a read, asked again.
    pub(super) fn wait_for(&self, api: &Client, id: &str, field: Field) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + self.timing.wait;
        let ended = |e: Option<Error>| {
            format!(
                "the pairing ended before the new machine was added{}; nothing was added",
                e.map(|e| format!(" ({})", e.code())).unwrap_or_default()
            )
        };
        loop {
            let p = match api.show_pairing(id) {
                Ok(p) => p,
                Err(e) if e.status == 0 && Instant::now() <= deadline => {
                    std::thread::sleep(self.timing.poll);
                    continue;
                }
                Err(e) => return Err(ended(Some(e))),
            };
            if let Some(b) = field.blob(&p) {
                return Ok(b);
            }
            if p.state == "dead" || Instant::now() > deadline {
                return Err(ended(None));
            }
            std::thread::sleep(self.timing.poll);
        }
    }
}

/// A's side once the reply is out.
pub(super) struct Sealed {
    pub(super) batch: gruntas_client::device_chain::Batch,
    /// The whole list with the new entry on its end.
    pub(super) entries: Vec<SignedEntry>,
    pub(super) await_ack: gruntas_client::pairing::AwaitAck,
    pub(super) name: String,
    pub(super) os: String,
    /// The new device and the seq of its add entry.
    pub(super) added: (DeviceId, u64),
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `s` without control characters: it is printed on a terminal.
pub(crate) fn printable(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// One step, sent once. When its answer is lost, the pairing is read back:
/// the step landed if it holds what was sent, and the pairing is over
/// otherwise — sending it again would be out of turn.
pub(super) fn a_step(
    api: &Client,
    id: &str,
    step: PairingStep,
    field: Field,
    message: &[u8],
) -> Result<(), Error> {
    match api.pairing_step(step, message) {
        Ok(_) => Ok(()),
        Err(e) if e.status == 0 => match api.show_pairing(id) {
            Ok(p) if field.blob(&p).as_deref() == Some(message) => Ok(()),
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// The reply, sent once. It carries the user key, so when its answer is
/// lost and the read-back fails too, nobody can say it did not land: it is
/// taken as sent, and the ack and the post follow, which list a machine
/// that may hold the key. Only a refusal, or a read-back that shows it did
/// not land, ends the pairing with nothing added.
pub(super) fn send_reply(api: &Client, id: &str, reply: &[u8]) -> Result<(), Error> {
    match api.pairing_step(PairingStep::Reply, reply) {
        Ok(_) => Ok(()),
        Err(e) if matches!(e.status, 0 | 502..=504) => match api.show_pairing(id) {
            Ok(p) if Field::SealedReply.blob(&p).as_deref() != Some(reply) => Err(e),
            _ => Ok(()),
        },
        Err(e) => Err(e),
    }
}

/// Posts the new device's entry and wrap, once. When the answer is lost the
/// list is read back: the post landed if the entry is on it.
pub(super) fn post_add(
    api: &Client,
    batch: &gruntas_client::device_chain::Batch,
) -> Result<(), Error> {
    let hex = e2e::hex;
    let post = ListPost {
        entries: batch
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect(),
        links: batch.links.iter().map(|l| hex(l)).collect(),
        wraps: batch
            .wraps
            .iter()
            .map(|(d, w)| (d.to_string(), hex(w)))
            .collect(),
        start_over: false,
    };
    match api.append_device_list(&post) {
        Ok(_) => Ok(()),
        Err(e) if e.status == 0 => {
            let first = hex(&batch.entries[0].bytes);
            match api.device_list_all() {
                Ok(list) if list.entries.iter().any(|x| x.entry == first) => Ok(()),
                _ => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}
