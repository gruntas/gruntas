//! A machine adds the new one when an approval arrives (the onboarding-link
//! spec, D7 steps 4–6, D9, D10; R-ONB2-12, R-ONB2-19). The person approved
//! the new machine (B) in a browser, whose approval key signed an
//! `AddMachine` act; the browser sealed the act, its approval and B's code
//! to each of the person's machines as an `addMachine` order, a host
//! command of its own seal (`add_machine::Order`). Each machine's presence
//! refresh carries it here (`Introductions::deliver_orders`).
//!
//! **Judged, then remembered.** The order is opened against the list as it
//! is now, and judged by D9's rule (`add_machine::accept`): the approval
//! keys the person published (held to the highest revision this machine
//! took, so a rolled-back record is refused), the pins every machine signed
//! (the `approver_pins` record, `add_machine::Record`), the pins this
//! machine signed at a browser's pairing (`own_pins`, counted here before
//! they travel) and its own terminal pins, its `remote` setting, and lock mode as this machine
//! holds it (`add_machine::Locks`, kept on disk). A machine whose `remote`
//! is off, or under lock mode, refuses, and another takes it. The request
//! it took is written to disk (`FILE`) before anything is sent, and a file
//! that does not read refuses every add, so neither a replayed order nor a
//! restart gives anyone a second pairing against B's code here.
//!
//! **Claimed.** Each machine that took the order signs a claim on the act
//! (`add_machine::Claim`); the registry keeps the first and answers it to
//! every claimer. A machine goes on only under its own valid claim, so of
//! the person's online machines one adds B; a registry that hands each its
//! own claim gets two pairings against one code, of which B answers one.
//!
//! **Paired and signed on.** The claiming machine opens the pairing for the
//! request (B steps it, keyless, by its mailbox) and runs today's SPAKE2
//! pairing as A with B's code (`PairA::with_code`), which fails unless the
//! keys, name and OS B's MAC covers are the act's. Then B is signed on
//! under its final name (`introduce::sign_on`, the `-2`, `-3` rule), the
//! entry posted, and B's keyless sign-in approved (OC01) for B's device
//! alone, so a sign-in the registry swapped in is collectable by nobody but
//! B. The add is announced (`joins::announce`, `How::Link`, by the browser
//! that approved it), and every other machine toasts it (`joins`).
//!
//! **Pins travel.** A pin a machine signs (`add_machine::pin`) is published
//! into the `approver_pins` record (`publish`; a pin from a browser's
//! pairing by `gruntas machines add`, and again by the presence refresh,
//! `learn`, while the record lacks it) and read by every machine,
//! which keeps what verifies on its own list: a registry that withholds or
//! rolls the record back takes away nothing a machine has read.
//!
//! **Learned before an order comes.** The approval keys and the
//! `approver_pins` record are read at host start and then on the presence
//! refresh, once a `LEARN_EVERY` (`Introductions::refresh_adds`), not only
//! when an order is judged: lock mode is taken and both floors raised
//! while the registry has no add to push, so one it serves later with the
//! pre-lock record finds this machine locked.

use super::introduce::{Introducer, Introductions, Stopped, a_step, now, post_add, sign_on};
use super::records::Registry;
use gruntas_api::sync::{DeliveredCommand, PairingStep};
use gruntas_client::add_machine::{
    AddMachine, AtTerminal, Claim, LockMode, Locks, Machine, Order, Pins, Recheck, Record, Refusal,
    Seen,
};
use gruntas_client::approval::ApprovalKeys;
use gruntas_client::assistant::{
    Fetched, OpenRecord, PutError, RecordKind, RecordStore, open_record, seal_record,
};
use gruntas_client::device_chain::{Chain, Kind};
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::pairing::PairA;
use gruntas_client::pairing_join::Field;
use gruntas_client::store::joined::{By, How};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

/// The file in gruntas's home what this machine took of adds is kept in.
pub const FILE: &str = "add-machine.json";

/// Beside it and the keys, written once before `FILE` first is: that this
/// machine has kept `FILE`, so `FILE` gone reads as an error, never as
/// nothing taken and no lock.
pub const WRITTEN: &str = "add-machine.written";

/// Beside `FILE`: the lock every read, change and write of it holds, the
/// server's (`judge`, `learn`) and the CLI's (`gruntas config set join`,
/// `gruntas machines remove`) alike, so neither writes back a copy it read
/// before the other's write: a lock taken, a request taken or a floor
/// raised is never undone on disk.
pub const LOCK: &str = "add-machine.lock";

/// How many order ids taken up are remembered in memory; the requests
/// taken are remembered on disk (`Seen`).
const KEEP: usize = 256;

/// How often the presence refresh reads the approval keys and the approver
/// pins with no order to judge (`Introductions::refresh_adds`).
pub const LEARN_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// Where an add reads this machine's settings and keeps what it took.
#[derive(Clone)]
pub struct Adding {
    /// The sessions directory, whose config holds `remote` and the terminal
    /// pins (`super::remote`).
    pub sessions: PathBuf,
    /// gruntas's home, where `FILE` is kept.
    pub home: PathBuf,
}

/// What this machine kept of adds by link, across restarts: the requests
/// it took, lock mode as it holds it, the highest revision of the approval
/// keys it took, and the pins and lock records it read. Every field is
/// required: a file short of one (`{}`, `[]`) does not read, so lock mode
/// and the requests taken are never read back as none (B01's review).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub seen: Seen,
    pub locks: Locks,
    pub approval_keys: u64,
    pub record: Record,
    /// The highest revision of the approver pins record read: one served
    /// older is a rollback, and the add waits.
    pub record_revision: u64,
}

impl Kept {
    /// What is kept under `home`; none yet, on a machine that never kept
    /// any (`WRITTEN`), is the default. A file that does not read, or is
    /// gone once kept, is an error: an add is refused rather than taken
    /// without the requests already taken and lock mode. Lock mode kept is
    /// sticky, whichever account it came from: a machine whose join took
    /// a pairing reply's locks (`take_carried`) and failed, and that then
    /// joined another account, holds a lock no machine there can lift. The
    /// recovery, which the error says too, is to remove `FILE` and
    /// `WRITTEN` from it before it joins again.
    pub fn read(home: &Path) -> Result<Kept, String> {
        let held = "It holds the approvals already used here and whether lock mode is on, so this machine takes no add by link without it; restore it from a backup of this machine, and add a machine with a code meanwhile: gruntas machines add. (A machine that holds a lock from an account it never joined, after a join that failed, is cleared by removing add-machine.json and add-machine.written from it before it joins again.)";
        match std::fs::read(home.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| format!("{FILE} does not read ({e}). {held}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && home.join(WRITTEN).exists() => {
                Err(format!(
                    "{FILE} is gone from {}, though this machine kept it. {held}",
                    home.display()
                ))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
            Err(e) => Err(format!("{FILE} could not be read: {e}")),
        }
    }

    /// `LOCK`, held until the guard drops (or the process ends): taken
    /// before `read`, kept past `write`. One process takes it once at a
    /// time; a second taker, in this process or another, waits.
    pub fn hold(home: &Path) -> Result<Held, String> {
        let path = home.join(LOCK);
        let mut open = std::fs::OpenOptions::new();
        open.create(true).truncate(false).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let f = open
            .open(&path)
            .map_err(|e| format!("{} could not be opened: {e}", path.display()))?;
        f.lock()
            .map_err(|e| format!("{} could not be locked: {e}", path.display()))?;
        Ok(Held(f))
    }

    /// Written and synced to disk; `WRITTEN` first, the first time.
    pub fn write(&self, home: &Path) -> Result<(), String> {
        if !home.join(WRITTEN).exists() {
            crate::daemon::registry::write_private_synced(home, WRITTEN, b"")
                .map_err(|e| format!("{WRITTEN} could not be written: {e}"))?;
        }
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::daemon::registry::write_private_synced(home, FILE, &bytes)
            .map_err(|e| format!("{FILE} could not be written: {e}"))
    }
}

/// `Kept::hold`'s guard: `LOCK` is let go when it drops.
pub struct Held(#[allow(dead_code)] std::fs::File);

/// The adds by link this host took up, in memory.
#[derive(Default)]
pub struct Adds {
    /// Order ids taken up, oldest first.
    handled: VecDeque<String>,
    busy: bool,
    /// How each order taken up ended, oldest first: its id and a code.
    outcomes: VecDeque<(String, String)>,
    /// When the records were last read with no order (`refresh_adds`), and
    /// the last error that said, so a registry that stays down is said once.
    learned: Option<Instant>,
    learn_said: Option<String>,
}

/// How one order ended.
#[derive(Debug)]
enum Outcome {
    /// B was added, under this name.
    Added(String),
    /// D9's rule refused it here.
    Refused(Refusal),
    /// Another machine's claim was kept: it adds B.
    Elsewhere,
    /// It went wrong after the request was taken.
    Failed(String),
    /// It could not be judged yet (the list, the records or the account
    /// could not be read): delivered again, it is tried again.
    Retry(String),
}

impl Outcome {
    fn code(&self) -> String {
        match self {
            Outcome::Added(_) => "added".into(),
            Outcome::Refused(r) => r.code().into(),
            Outcome::Elsewhere => "elsewhere".into(),
            Outcome::Failed(_) => "failed".into(),
            Outcome::Retry(_) => "retry".into(),
        }
    }

    /// Whether it ended here for good: added, another machine's, failed
    /// after the request was taken, or refused for what no later delivery
    /// changes (seen, expired, invalid, not a machine). An order refused
    /// for this machine's settings or what it has read so far (`remote`
    /// off, lock mode, an approver not yet pinned) is judged again when it
    /// is delivered again, as is one that could not be judged.
    fn ended(&self) -> bool {
        match self {
            Outcome::Added(_) | Outcome::Elsewhere | Outcome::Failed(_) => true,
            Outcome::Refused(r) => matches!(
                r,
                Refusal::Seen | Refusal::Expired | Refusal::Invalid { .. } | Refusal::NotAMachine
            ),
            Outcome::Retry(_) => false,
        }
    }
}

/// Whether a delivered command is an add's order: from a browser on
/// `chain`, and opening as one to `me`. Only these go to
/// `Introductions::deliver_orders`.
pub fn is_order(d: &DeliveredCommand, me: &DeviceId, keys: &UserKeys, chain: &Chain) -> bool {
    let Some(from) = DeviceId::parse(&d.from) else {
        return false;
    };
    d.workspace.is_empty()
        && chain
            .devices()
            .iter()
            .any(|x| x.id() == from && x.kind == Kind::Browser)
        && Order::open(
            &d.sealed,
            &d.id.to_ascii_lowercase(),
            &from,
            me,
            keys,
            chain,
        )
        .is_ok()
}

/// The commands a presence refresh carried, split as the refresh hands
/// them out (`announce`): the add's orders to `introductions` with where
/// it keeps what it took (`at`), and the rest returned, for the host's
/// commands (`Commands::take`). An order never reaches the host's
/// commands; a host that does not add machines (no introductions or no
/// home) says it dropped one.
pub fn route(
    commands: Vec<DeliveredCommand>,
    me: &DeviceId,
    keys: &UserKeys,
    chain: &Chain,
    introductions: Option<&Arc<Introductions>>,
    at: Option<Adding>,
) -> Vec<DeliveredCommand> {
    let (orders, rest): (Vec<_>, Vec<_>) = commands
        .into_iter()
        .partition(|d| is_order(d, me, keys, chain));
    match (introductions, at) {
        _ if orders.is_empty() => {}
        (Some(i), Some(at)) => i.deliver_orders(orders, at),
        _ => eprintln!(
            "gruntas: an add by link you approved reached this machine, which does not add machines; another of yours will"
        ),
    }
    rest
}

impl Introductions {
    /// The orders a presence refresh carried, each judged and, when taken
    /// and claimed here, run on a thread of their own, one at a time.
    pub fn deliver_orders(self: &Arc<Self>, orders: Vec<DeliveredCommand>, at: Adding) {
        let fresh: Vec<DeliveredCommand> = {
            let mut a = self.adds_lock();
            if a.busy {
                return;
            }
            let fresh: Vec<DeliveredCommand> = orders
                .into_iter()
                .filter(|d| !a.handled.contains(&d.id.to_ascii_lowercase()))
                .collect();
            if fresh.is_empty() {
                return;
            }
            a.busy = true;
            fresh
        };
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name("gruntas-add-link".into())
            .spawn(move || {
                for d in &fresh {
                    let id = d.id.to_ascii_lowercase();
                    let outcome =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| this.add(d, &at)))
                            .unwrap_or_else(|_| Outcome::Failed("the add panicked".into()));
                    match &outcome {
                        Outcome::Added(name) => {
                            eprintln!("gruntas: added {name} by a link you approved")
                        }
                        Outcome::Refused(r) => {
                            eprintln!("gruntas: an add by link was not taken here: {r}")
                        }
                        Outcome::Elsewhere => {}
                        Outcome::Failed(why) | Outcome::Retry(why) => {
                            eprintln!("gruntas: an add by link did not complete here: {why}")
                        }
                    }
                    // Ended here for good: answered, so the registry stops
                    // delivering it (its slot is this machine's), and said how.
                    if outcome.ended() {
                        this.answer_order(d, &outcome);
                    }
                    let mut a = this.adds_lock();
                    if outcome.ended() {
                        a.handled.push_back(id.clone());
                        while a.handled.len() > KEEP {
                            a.handled.pop_front();
                        }
                    }
                    a.outcomes.push_back((id, outcome.code()));
                    while a.outcomes.len() > KEEP {
                        a.outcomes.pop_front();
                    }
                }
                this.adds_lock().busy = false;
            });
        if spawned.is_err() {
            self.adds_lock().busy = false;
        }
    }

    /// How each order taken up ended, oldest first: its id and `added`,
    /// `elsewhere`, `failed`, `retry`, or the refusal's code.
    pub fn add_outcomes(&self) -> Vec<(String, String)> {
        self.adds_lock().outcomes.iter().cloned().collect()
    }

    /// The order `d` answered with how it ended (`HostAnswer::AddEnded`),
    /// sealed to its sender. An answer that does not land is said, and
    /// the registry drops the order at its ten minutes.
    fn answer_order(&self, d: &DeliveredCommand, outcome: &Outcome) {
        let sent = (|| -> Result<(), String> {
            let i = (self.build)().map_err(|(code, message)| format!("{message} ({code})"))?;
            let from = DeviceId::parse(&d.from).ok_or("the order names no sender")?;
            let id = d.id.to_ascii_lowercase();
            let answer = gruntas_client::host_command::HostAnswer::AddEnded {
                outcome: outcome.code(),
            };
            let sealed = gruntas_client::host_command::seal_answer(
                &answer,
                &id,
                &i.device,
                &from,
                &i.keys,
                i.chain.generation(),
            )?;
            i.api
                .answer_host_command(&id, &sealed)
                .map_err(|e| super::announce::words(&e))
        })();
        if let Err(e) = sent {
            eprintln!("gruntas: an add by link's order could not be answered: {e}");
        }
    }

    /// The presence refresh's word that it went out (and the host's start,
    /// its first): at most once a `LEARN_EVERY`, and never while an add
    /// runs (which reads them itself), the approval keys and the approver
    /// pins are read on a thread of their own (`learn_now`).
    pub fn refresh_adds(self: &Arc<Self>, at: Adding) {
        {
            let a = self.adds_lock();
            if a.busy || a.learned.is_some_and(|t| t.elapsed() < LEARN_EVERY) {
                return;
            }
        }
        let this = self.clone();
        let _ = std::thread::Builder::new()
            .name("gruntas-add-learn".into())
            .spawn(move || {
                let said = this.learn_now(&at).err();
                let mut a = this.adds_lock();
                if said.is_some() && said != a.learn_said {
                    eprintln!("gruntas: {}", said.as_deref().unwrap_or_default());
                }
                a.learn_said = said;
            });
    }

    /// The approval keys and the approver pins read now, with no order:
    /// lock mode taken, both floors raised and kept on disk (`learn`). Not
    /// while an add runs; an error says what could not be read.
    pub fn learn_now(&self, at: &Adding) -> Result<(), String> {
        {
            let mut a = self.adds_lock();
            if a.busy {
                return Err("an add by link is under way".into());
            }
            a.busy = true;
            a.learned = Some(Instant::now());
        }
        let learned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let i = (self.build)().map_err(|(code, message)| format!("{message} ({code})"))?;
            let person = i.api.user_id().map_err(|e| super::announce::words(&e))?;
            learn(&i, &person, at)
        }))
        .unwrap_or_else(|_| Err("reading the approver pins panicked".into()));
        self.adds_lock().busy = false;
        learned
    }

    fn adds_lock(&self) -> std::sync::MutexGuard<'_, Adds> {
        self.adds.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One order, from its seal to B signed on and announced.
    fn add(&self, d: &DeliveredCommand, at: &Adding) -> Outcome {
        let i = match (self.build)() {
            Ok(i) => i,
            Err((code, message)) => return Outcome::Retry(format!("{message} ({code})")),
        };
        let id = d.id.to_ascii_lowercase();
        let Some(from) = DeviceId::parse(&d.from) else {
            return Outcome::Failed("the order names no sender".into());
        };
        // Opened against the list as it is now: a browser removed since, or
        // a user key rotated since, opens nothing.
        let opened = match Order::open(&d.sealed, &id, &from, &i.device, &i.keys, &i.chain) {
            Ok(o) => o,
            Err(e) => return Outcome::Failed(format!("the order does not open: {e}")),
        };
        let person = match i.api.user_id() {
            Ok(p) => p,
            Err(e) => return Outcome::Retry(super::announce::words(&e)),
        };
        let act = opened.act().clone();
        // Written whatever came of it, so lock mode and the floors taken
        // outlive a restart; and before anything is sent when it was taken.
        let (judged, written) = match judge(&i, &person, at, |m, seen| opened.accept(m, seen)) {
            Ok(j) => j,
            // Lock mode this machine holds refuses whatever the registry
            // served or withheld.
            Err(_) if Kept::read(&at.home).is_ok_and(|k| k.locks.on()) => {
                return Outcome::Refused(Refusal::Locked);
            }
            Err(e) => return Outcome::Retry(e),
        };
        let taken = match judged {
            Ok(t) => t,
            Err(r) => {
                if let Err(e) = written {
                    eprintln!("gruntas: {e}");
                }
                return Outcome::Refused(r);
            }
        };
        if let Err(e) = written {
            return Outcome::Failed(e);
        }
        match self.claimed(&i, &act) {
            Ok(true) => {}
            Ok(false) => return Outcome::Elsewhere,
            Err(e) => return Outcome::Failed(e),
        }
        let link = match i.api.pairing_link(&act.request) {
            Ok(l) => l,
            Err(e) => {
                return Outcome::Failed(format!(
                    "the request could not be read: {}",
                    super::announce::words(&e)
                ));
            }
        };
        let pairing = match self.open_pairing(&i, &act.request) {
            Ok(p) => p,
            Err(e) => return Outcome::Failed(e),
        };
        let a = match PairA::with_code(person.clone(), i.device, taken.code, taken.expect) {
            Ok(a) => a,
            Err(e) => return Outcome::Failed(e.0),
        };
        let paired = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.pair(&i, &pairing.id, a, |i: &Introducer| {
                recheck(i, &person, at, &taken.recheck)
            })
        }))
        .unwrap_or_else(|_| Err(Stopped::Quiet("the pairing panicked".into())));
        let (sealed, i) = match paired {
            Ok(s) => s,
            Err(Stopped::Quiet(why) | Stopped::Said(why)) => {
                let _ = i.api.end_pairing();
                return Outcome::Failed(why);
            }
        };
        // The reply went out with the user key in it: from here the entry
        // is posted whatever B does, so a machine that may hold the key is
        // listed, as a code's add does.
        let acked = self
            .wait_for(&i.api, &pairing.id, Field::JoinerAck)
            .and_then(|ack| {
                sealed
                    .await_ack
                    .receive_ack(&ack)
                    .map_err(|_| "the new machine's acknowledgement did not check".to_string())
            });
        if acked.is_err() {
            let _ = i.api.end_pairing();
        }
        if let Err(e) = post_add(&i.api, &sealed.batch) {
            return Outcome::Failed(format!(
                "'{}' was sent your key, but could not be listed ({}): check gruntas machines",
                sealed.name,
                e.code()
            ));
        }
        if let Some(Err(e)) = i.keep.as_ref().map(|k| k(&sealed.entries)) {
            eprintln!("gruntas: the list could not be kept after adding a machine: {e}");
        }
        let (b, _) = sealed.added;
        // B's keyless sign-in, approved for B's device alone (OC01). One
        // that fails leaves B listed and never signed in, which B says it
        // was not added: so it is a failure here too, never `Added`, and
        // says how to remove what is listed.
        let signed_in = match &acked {
            Ok(_) => approve_sign_in(&i, &link.sign_in, b).map_err(|e| format!("'{0}' is listed, and its sign-in could not be approved ({e}). To remove it: gruntas machines remove '{0}'", sealed.name)),
            Err(_) => Ok(()),
        };
        if let Err(e) = super::joins::announce(
            &i.api,
            &i.keys,
            &i.chain,
            i.device,
            &i.signing,
            sealed.added,
            How::Link,
            By::Browser {
                device: taken.approver.device.to_string(),
            },
        ) {
            eprintln!(
                "gruntas: the new machine's announcement could not be written; your machines say it joined, how unknown: {e}"
            );
        }
        match acked {
            Ok(_) => match signed_in {
                Ok(()) => Outcome::Added(sealed.name),
                Err(why) => Outcome::Failed(why),
            },
            Err(why) => Outcome::Failed(format!(
                "'{}' was sent your key but never confirmed it: {why}",
                sealed.name
            )),
        }
    }

    /// Whether the claim the registry keeps for `act` is this machine's own,
    /// once this machine's is sent; an error when that could not be told,
    /// so it is not taken for another machine's add.
    fn claimed(&self, i: &Introducer, act: &AddMachine) -> Result<bool, String> {
        let claim = Claim::new(act, &i.device, &i.signing)
            .map_err(|e| format!("the claim could not be signed: {e:?}"))?;
        let json = serde_json::to_value(&claim).map_err(|e| e.to_string())?;
        let kept = i
            .api
            .claim_add_link(&act.request, &json)
            .map_err(|e| {
                format!(
                    "the add could not be claimed: {}",
                    super::announce::words(&e)
                )
            })?
            .machine_claim;
        // A 200 with no claim kept, or one that does not read, is the
        // registry withholding it: an error, never another machine's add.
        let kept = kept
            .filter(|v| !v.is_null())
            .ok_or("the registry kept no claim for the add")?;
        let kept: Claim = serde_json::from_value(kept)
            .map_err(|_| "the claim the registry kept does not read".to_string())?;
        Ok(kept.is_mine(act, &i.device, &i.chain))
    }

    /// The pairing for the request opened, waiting while another pairing
    /// of the person's is open, within the window.
    fn open_pairing(
        &self,
        i: &Introducer,
        route: &str,
    ) -> Result<gruntas_api::sync::Pairing, String> {
        let deadline = Instant::now() + self.timing.wait;
        loop {
            match i.api.open_link_pairing(route) {
                Ok(p) => return Ok(p),
                Err(e) if e.code() == "pairing_open" && Instant::now() < deadline => {
                    std::thread::sleep(self.timing.poll)
                }
                Err(e) => {
                    return Err(format!(
                        "the pairing could not be opened: {}",
                        super::announce::words(&e)
                    ));
                }
            }
        }
    }

    /// From B's hello to the reply: B's confirmation checked against the
    /// act (`PairA::with_code`), the add judged again on the list as it is
    /// then (`recheck`), and B signed on to that list, which is returned.
    fn pair(
        &self,
        i: &Introducer,
        id: &str,
        a: PairA,
        recheck: impl Fn(&Introducer) -> Result<(), String>,
    ) -> Result<(super::introduce::Sealed, Introducer), Stopped> {
        let quiet = |why: String| Stopped::Quiet(why);
        let hello = self
            .wait_for(&i.api, id, Field::JoinerMessage)
            .map_err(quiet)?;
        let (await_confirm, spake) = a
            .receive_hello(&hello)
            .map_err(|_| quiet("the new machine's hello did not read; nothing was added".into()))?;
        a_step(
            &i.api,
            id,
            PairingStep::Answer,
            Field::InitiatorMessage,
            &spake,
        )
        .map_err(|e| {
            quiet(format!(
                "the pairing ended ({}); nothing was added",
                e.code()
            ))
        })?;
        let confirmation = self
            .wait_for(&i.api, id, Field::JoinerConfirmation)
            .map_err(quiet)?;
        // A wrong code, or keys, a name or an OS other than the approved
        // ones, fail here: nothing is added.
        let confirmed = await_confirm.receive_confirm(&confirmation).map_err(|_| {
            quiet("the machine that answered is not the one approved; nothing was added".into())
        })?;
        // The waits can outlast the act, the browser's place on the list,
        // or the person's settings: judged again, on the list as it is now,
        // before the user key goes out.
        let now = (self.build)().map_err(|(code, message)| {
            quiet(format!(
                "the add could not be judged again ({message}, {code}); nothing was added"
            ))
        })?;
        recheck(&now).map_err(|why| quiet(format!("{why}; nothing was added")))?;
        sign_on(&now, id, confirmed).map(|s| (s, now))
    }
}

/// D9's rule run by `f` on this machine as it is now: the approval keys
/// held to the highest revision taken, the approver pins to the highest
/// revision read, lock records taken into lock mode. What changed is
/// written whatever `f` decided, and how that went is returned with it.
/// An error is an add that cannot be judged yet.
fn judge<R>(
    i: &Introducer,
    person: &str,
    at: &Adding,
    f: impl FnOnce(&Machine<'_>, &mut Seen) -> R,
) -> Result<(R, Result<(), String>), String> {
    let _held = Kept::hold(&at.home)?;
    let mut kept = Kept::read(&at.home)?;
    let keys = match take(i, person, &mut kept) {
        Ok(k) => k,
        Err(e) => {
            // A floor raised, or a lock taken, before the error still holds.
            if let Err(w) = kept.write(&at.home) {
                eprintln!("gruntas: {w}");
            }
            return Err(e);
        }
    };
    let mut record = kept.record.verified(person, &i.chain);
    // This machine's own pins from a browser's pairing count here as soon
    // as they are kept, published or not (they approve adds only).
    record.merge(&Record {
        pins: own_pins(&at.home, person, &i.device, &i.chain),
        locks: Vec::new(),
    });
    let terminal = super::remote::pins(&at.sessions);
    let m = Machine {
        person,
        chain: &i.chain,
        keys: &keys,
        pins: Pins {
            signed: &record.pins,
            terminal: &terminal,
        },
        remote: super::remote::level(&at.sessions),
        locked: kept.locks.on(),
        now: jiff::Timestamp::now(),
    };
    let decided = f(&m, &mut kept.seen);
    Ok((decided, kept.write(&at.home)))
}

/// What a machine learns with no order to judge (the advisor's first
/// finding): the approval keys and the approver pins read, both floors
/// raised, lock records taken into lock mode, and kept on disk. A lock set
/// is so held before any add the registry could push past it.
pub fn learn(i: &Introducer, person: &str, at: &Adding) -> Result<(), String> {
    let _held = Kept::hold(&at.home)?;
    let mut kept = Kept::read(&at.home)?;
    let read = take(i, person, &mut kept);
    // This machine's pins from a browser's pairing the record lacks, so
    // they travel to every machine (D9). Only once the record was read, so
    // a read that failed is never taken as a record without them.
    let published = match &read {
        Ok(_) => {
            let own: Vec<_> = own_pins(&at.home, person, &i.device, &i.chain)
                .into_iter()
                .filter(|p| !kept.record.pins.contains(p))
                .collect();
            if own.is_empty() {
                Ok(())
            } else {
                let w = Writer {
                    api: &i.api,
                    person,
                    keys: &i.keys,
                    chain: &i.chain,
                    device: i.device,
                    signing: &i.signing,
                };
                let add = Record {
                    pins: own,
                    locks: Vec::new(),
                };
                publish(&w, &add).map(|()| {
                    kept.record.merge(&add);
                })
            }
        }
        Err(_) => Ok(()),
    };
    kept.write(&at.home)?;
    read.map(|_| ())?;
    published
}

/// The pins this machine signed at a browser's pairing, kept in the global
/// config in gruntas's `home` (`add_machine::SIGNED_PINS_KEY`, written by
/// `gruntas machines add`): only its own (`me`'s), and only those that
/// verify on `chain` for `person`. None when the config does not read.
pub fn own_pins(
    home: &Path,
    person: &str,
    me: &DeviceId,
    chain: &Chain,
) -> Vec<gruntas_client::add_machine::Pin> {
    let raw =
        crate::connect::read_config(&home.join(gruntas_api::home::CONFIG)).unwrap_or_default();
    let me = me.to_string();
    gruntas_client::add_machine::Pin::read(raw.get(gruntas_client::add_machine::SIGNED_PINS_KEY))
        .into_iter()
        .filter(|p| p.machine == me && p.verifies(person, chain))
        .collect()
}

/// This machine's own pins from a browser's pairing (`own_pins`, read from
/// the config in gruntas's `home`) published into the `approver_pins`
/// record, as `gruntas machines add` does once it kept one. Nothing is
/// written when the record holds them all.
pub fn publish_own(w: &Writer<'_>, home: &Path) -> Result<(), String> {
    let pins = own_pins(home, w.person, &w.device, w.chain);
    if pins.is_empty() {
        return Ok(());
    }
    publish(
        w,
        &Record {
            pins,
            locks: Vec::new(),
        },
    )
}

/// The approval keys and the approver pins read into `kept`: the floors
/// raised (only by a record that opened at its row's revision), what
/// verifies merged in, and the lock records taken into lock mode, also
/// when a read then fails. The approval keys are returned.
fn take(i: &Introducer, person: &str, kept: &mut Kept) -> Result<ApprovalKeys, String> {
    // Each read on its own: approval keys withheld still let the pins and
    // locks be read, and the other way round.
    let keys = approval_keys(i, person, kept);
    let pins = read_stored(&i.api, person, &i.keys).and_then(|stored| {
        if let Some(revision) = stored.opened {
            if revision < kept.record_revision {
                return Err(format!("the approver pins the registry serves (revision {revision}) are older than the ones read here (revision {})", kept.record_revision));
            }
            kept.record_revision = revision;
        }
        kept.record.merge(&stored.record.verified(person, &i.chain));
        Ok(())
    });
    let record = kept.record.verified(person, &i.chain);
    kept.locks.take(person, &i.chain, &record.locks);
    let keys = keys?;
    pins.map(|_| keys)
}

/// A taken add judged again (`Recheck`) on `i`, this machine as it is now.
fn recheck(i: &Introducer, person: &str, at: &Adding, r: &Recheck) -> Result<(), String> {
    match judge(i, person, at, |m, _| r.again(m))? {
        (Ok(()), Ok(())) => Ok(()),
        (Err(refused), _) => Err(format!("it is no longer allowed here: {refused}")),
        (Ok(()), Err(e)) => Err(e),
    }
}

/// B's keyless sign-in approved for B's device, by this machine.
fn approve_sign_in(i: &Introducer, sign_in: &str, b: DeviceId) -> Result<(), String> {
    let workspace = i
        .api
        .verify_key()
        .map_err(|e| super::announce::words(&e))?
        .workspace;
    let expires_at = now() + gruntas_client::enrol::APPROVAL_LIFETIME;
    let signature =
        gruntas_client::enrol::sign_approval(&i.signing, sign_in, b, &workspace, expires_at)
            .map_err(|e| e.0)?;
    i.api
        .approve_cli_authorization(sign_in, &b.to_string(), expires_at, &signature)
        .map(|_| ())
        .map_err(|e| super::announce::words(&e))
}

/// The person's published approval keys, held to the highest revision this
/// machine took (`kept.approval_keys`), which it raises.
fn approval_keys(i: &Introducer, person: &str, kept: &mut Kept) -> Result<ApprovalKeys, String> {
    let row = match Registry(&i.api).get(RecordKind::ApprovalKeys, 0) {
        Ok(Fetched::Record(row)) => row,
        Ok(_) if kept.approval_keys == 0 => return Ok(ApprovalKeys::default()),
        Ok(_) => return Err("your published approval keys are withheld".into()),
        Err(e) => {
            return Err(format!(
                "your published approval keys could not be read: {}",
                e.message
            ));
        }
    };
    let at = OpenRecord {
        person,
        keys: &i.keys,
        chain: &i.chain,
        seen: Some(kept.approval_keys),
        pins: &[],
        epoch: 0,
        attributed: false,
        floors: gruntas_client::assistant::attributed::Floors::NONE,
    };
    let opened = open_record::<ApprovalKeys>(&row.sealed, &at)
        .map_err(|e| format!("your published approval keys are refused: {e}"))?;
    kept.approval_keys = kept.approval_keys.max(opened.revision);
    Ok(opened.record)
}

/// The `approver_pins` record as the registry serves it: what opened of
/// it, the row's revision (what a write must name), and the revision it
/// was sealed at when it opened (none is revision 0, opened). Its entries
/// are not yet held to the list (`Record::verified`), so its writer is not
/// either: a record last written by a machine since removed still gives
/// what verifies. One that does not open (sealed under a generation this
/// machine no longer holds, not the person's, or sealed at another
/// revision than the row's) is taken as withheld: nothing is read from it,
/// it raises no floor, and the next `publish` writes the record afresh
/// over it.
fn read_stored(api: &gruntas_api::Client, person: &str, keys: &UserKeys) -> Result<Stored, String> {
    match Registry(api).get(RecordKind::ApproverPins, 0) {
        Ok(Fetched::Record(row)) => match Record::open(&row.sealed, person, row.revision, keys) {
            Ok(record) => Ok(Stored {
                record,
                row: row.revision,
                opened: Some(row.revision),
            }),
            Err(e) => {
                eprintln!(
                    "gruntas: the approver pins the registry serves do not open here ({e}); the ones read before still count"
                );
                Ok(Stored {
                    record: Record::default(),
                    row: row.revision,
                    opened: None,
                })
            }
        },
        Ok(_) => Ok(Stored {
            record: Record::default(),
            row: 0,
            opened: Some(0),
        }),
        Err(e) => Err(format!(
            "the approver pins could not be read: {}",
            e.message
        )),
    }
}

/// The `approver_pins` record as `read_stored` read it.
struct Stored {
    record: Record,
    row: u64,
    opened: Option<u64>,
}

/// The `approver_pins` record as the registry serves it.
pub fn read_record(
    api: &gruntas_api::Client,
    person: &str,
    keys: &UserKeys,
) -> Result<Record, String> {
    read_stored(api, person, keys).map(|s| s.record)
}

/// This device's word, what `publish` writes with.
pub struct Writer<'a> {
    pub api: &'a gruntas_api::Client,
    pub person: &'a str,
    pub keys: &'a UserKeys,
    pub chain: &'a Chain,
    pub device: DeviceId,
    pub signing: &'a SigningKey,
}

/// The person's lock records as this machine holds them under `home`:
/// the record the registry serves merged into what it kept, and taken into
/// lock mode. A record that can't be read takes nothing away. The caller
/// holds `LOCK` from here to the write.
fn held_locks(w: &Writer<'_>, home: &Path) -> Result<Kept, String> {
    let mut kept = Kept::read(home)?;
    let served = read_record(w.api, w.person, w.keys)?;
    kept.record.merge(&served.verified(w.person, w.chain));
    let record = kept.record.verified(w.person, w.chain);
    kept.locks.take(w.person, w.chain, &record.locks);
    Ok(kept)
}

/// `add`, lock records this machine just signed, taken into what it keeps
/// under `home` and written there, then published: this machine holds its
/// own word before any other can read it (B03).
fn keep_and_publish(
    w: &Writer<'_>,
    home: &Path,
    mut kept: Kept,
    add: Record,
) -> Result<Kept, String> {
    kept.record.merge(&add);
    let record = kept.record.verified(w.person, w.chain);
    kept.locks.take(w.person, w.chain, &record.locks);
    kept.write(home)?;
    publish(w, &add)?;
    Ok(kept)
}

/// Lock mode turned on (`on`) or off at this machine's terminal (D9,
/// `gruntas config set join`): the lock records read first, so a lock
/// numbers past every record this machine signed and an unlock lifts every
/// lock held open, then signed, kept and published. Whether lock mode is on
/// here after.
pub fn set_lock_mode(
    w: &Writer<'_>,
    home: &Path,
    on: bool,
    person_at: AtTerminal,
) -> Result<bool, String> {
    let _held = Kept::hold(home)?;
    let kept = held_locks(w, home)?;
    let now = jiff::Timestamp::now();
    let signed = if on {
        vec![
            kept.locks
                .lock(w.person, now, &w.device, w.signing, person_at)?,
        ]
    } else {
        kept.locks
            .unlock(w.person, now, &w.device, w.signing, person_at)?
    };
    let kept = keep_and_publish(
        w,
        home,
        kept,
        Record {
            pins: Vec::new(),
            locks: signed,
        },
    )?;
    Ok(kept.locks.on())
}

/// The open locks of `removed`, signed again by this machine as it removes
/// it (D9, `Locks::carry`), kept and published: the lock records read
/// first, so a lock this machine never saw is carried too, and machines
/// that never read it hold it once `removed` is off the list.
pub fn carry_locks(w: &Writer<'_>, home: &Path, removed: &DeviceId) -> Result<(), String> {
    let _held = Kept::hold(home)?;
    let kept = held_locks(w, home)?;
    let Some(carried) = kept.locks.carry(
        w.person,
        removed,
        jiff::Timestamp::now(),
        &w.device,
        w.signing,
    )?
    else {
        return Ok(());
    };
    keep_and_publish(
        w,
        home,
        kept,
        Record {
            pins: Vec::new(),
            locks: vec![carried],
        },
    )
    .map(|_| ())
}

/// The lock records this machine keeps under `home`, for the pairing
/// reply that adds a machine to carry (D9; to-do 10619423892): what
/// verifies on `chain` for `person`, compacted as it is published
/// (`Record::published`), so the new machine holds lock mode before it
/// reads anything the registry serves. `me` and `signing` are this
/// machine's.
///
/// The carry is held to what this machine holds, not only to the records
/// it kept (the review's M1, M2): while lock mode is on here, what is
/// carried must turn lock mode on for a machine that held none. A lock
/// whose signer was removed no longer verifies, so when the remover's
/// carry was withheld from this machine, it carries that lock again
/// itself (`Locks::carry`, as `machines remove` does), keeps the carry,
/// and sends it. If what it would send still locks nothing (the registry
/// named another person to both sides, say), the add is refused rather
/// than a machine added unlocked. A kept state that does not read, or a
/// carry over what a reply holds, is an error too.
///
/// The record the registry serves is read first (as `held_locks` does), so
/// a carry the remover published is taken and none is signed here. A carry
/// this machine signed is published once kept, as `carry_locks` does, so
/// an unlock anywhere lifts it: one the record served lacks is published
/// again on the next add, and one that can't be published refuses the add
/// (the second review's Major). `w` is this machine's word, its `chain` the
/// list the reply carries, and `home` gruntas's.
pub fn carried(w: &Writer<'_>, home: &Path) -> Result<Vec<LockMode>, String> {
    let (person, chain, me) = (w.person, w.chain, w.device);
    let _held = Kept::hold(home)?;
    let mut kept = Kept::read(home)?;
    // A read that fails takes nothing away: what was kept still carries.
    let served = read_record(w.api, person, w.keys).map(|s| s.verified(person, chain));
    if let Ok(served) = &served {
        kept.record.merge(served);
        let record = kept.record.verified(person, chain);
        kept.locks.take(person, chain, &record.locks);
    }
    let compacted = |kept: &Kept| {
        kept.record
            .verified(person, chain)
            .published(person, chain)
            .locks
    };
    let afresh = |locks: &[LockMode]| {
        let mut fresh = Locks::default();
        fresh.take(person, chain, locks);
        fresh
    };
    let listed = |machine: &str| {
        chain
            .devices()
            .iter()
            .any(|x| x.id().to_string() == machine && x.kind == Kind::Device)
    };
    let mut locks = compacted(&kept);
    if kept.locks.on() {
        // Every open lock of a machine off the list that the records sent
        // would not hold open (the second review's security Minor 2), so
        // the new machine holds no fewer than this one.
        let fresh = afresh(&locks);
        let open_afresh = |h: &gruntas_client::add_machine::Held| {
            fresh
                .machines
                .iter()
                .any(|f| f.machine == h.machine && f.locked == h.locked && f.locked > f.lifted)
        };
        let off: Vec<DeviceId> = kept
            .locks
            .machines
            .iter()
            .filter(|h| h.locked > h.lifted && !listed(&h.machine) && !open_afresh(h))
            .filter_map(|h| DeviceId::parse(&h.machine))
            .collect();
        let now = jiff::Timestamp::now();
        for removed in off {
            if let Some(carry) = kept.locks.carry(person, &removed, now, &me, w.signing)? {
                kept.record.merge(&Record {
                    pins: Vec::new(),
                    locks: vec![carry],
                });
                let record = kept.record.verified(person, chain);
                kept.locks.take(person, chain, &record.locks);
            }
        }
        locks = compacted(&kept);
        if !afresh(&locks).on() {
            let off_list = kept
                .locks
                .machines
                .iter()
                .any(|h| h.locked > h.lifted && !listed(&h.machine));
            // What clears it when a retry doesn't (the second reviews'
            // Minors): a lock from an account this machine never joined,
            // or, all its locks' machines listed, none of their records
            // verifying here.
            let lasting = if off_list {
                "this machine may hold a lock from an account it never joined, which removing add-machine.json and add-machine.written from it clears"
            } else {
                "turn lock mode off and on again here (gruntas config set join link, then gruntas config set join code), then add it"
            };
            return Err(format!(
                "lock mode is on here, and the lock records this machine holds would not lock the new machine (the registry may have named another person), so nothing was added. Run it again later; if it says this again, {lasting}"
            ));
        }
    }
    kept.write(home)?;
    // While locked here, this machine's carries (its own locks naming only
    // machines off the list) that the record served lacks, published, so
    // an unlock anywhere reads and lifts them. A served record that could
    // not be read lacks them all.
    let own_carry = |l: &LockMode| {
        l.on && l.machine == me.to_string()
            && !l.names.is_empty()
            && l.names.iter().all(|n| !listed(&n.machine))
    };
    let unpublished: Vec<LockMode> = if kept.locks.on() {
        kept.record
            .verified(person, chain)
            .locks
            .into_iter()
            .filter(|l| own_carry(l) && served.as_ref().map_or(true, |s| !s.locks.contains(l)))
            .collect()
    } else {
        Vec::new()
    };
    if !unpublished.is_empty() {
        publish(w, &Record { pins: Vec::new(), locks: unpublished })
            .map_err(|e| format!("this machine carried a lock again itself and could not publish it ({e}), so nothing was added: an unlock at another machine would not lift it. Run it again later"))?;
    }
    if locks.len() > gruntas_client::pairing_payload::MAX_LOCKS {
        return Err(format!(
            "this machine holds {} lock records, more than a pairing reply carries, so nothing was added",
            locks.len()
        ));
    }
    Ok(locks)
}

/// The lock records a pairing reply carried to this machine (D9), taken
/// into what it keeps under `home` before it holds the user key, so it is
/// locked from its first start whatever the registry withholds. Each is
/// held to `chain`, the list the reply verified, for `person`, exactly as
/// a record read from the registry is (`Locks::take`): one no machine on
/// it signed is dropped, and an unlock lifts only the lock it names. What
/// was kept before stays.
pub fn take_carried(
    home: &Path,
    person: &str,
    chain: &Chain,
    locks: &[LockMode],
) -> Result<(), String> {
    let carried = Record {
        pins: Vec::new(),
        locks: locks.to_vec(),
    }
    .verified(person, chain);
    if carried.locks.is_empty() {
        return Ok(());
    }
    let _held = Kept::hold(home)?;
    let mut kept = Kept::read(home)?;
    kept.record.merge(&carried);
    let record = kept.record.verified(person, chain);
    kept.locks.take(person, chain, &record.locks);
    kept.write(home)
}

/// `add`'s pins and lock records published into the `approver_pins`
/// record: merged into what it holds, less only what the list settles no
/// longer counts, lock records compacted (`Record::published`), and
/// written at the next revision; read again and written once more when
/// another write landed first.
pub fn publish(w: &Writer<'_>, add: &Record) -> Result<(), String> {
    for _ in 0..2 {
        let Stored {
            record: stored,
            row: revision,
            ..
        } = read_stored(w.api, w.person, w.keys)?;
        let mut merged = stored.clone();
        merged.merge(add);
        let record = merged.published(w.person, w.chain);
        if record == stored {
            return Ok(());
        }
        let next = revision
            .checked_add(1)
            .ok_or("the approver pins are at a revision that cannot be raised")?;
        let sealed = seal_record(
            &record,
            w.person,
            next,
            &w.device,
            w.signing,
            w.keys,
            w.chain.generation(),
        )
        .map_err(|e| e.to_string())?;
        match Registry(w.api).put(RecordKind::ApproverPins, &sealed, next, revision) {
            Ok(_) => return Ok(()),
            Err(PutError::Conflict { .. }) => continue,
            Err(PutError::Refused(e)) => {
                return Err(format!(
                    "the approver pins could not be written: {}",
                    e.message
                ));
            }
        }
    }
    Err("the approver pins changed twice while this one was written; run it again".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B01's review: lock mode kept on disk never reads back as off. A
    /// file that does not read is an error, not `Kept::default()`.
    #[test]
    fn a_kept_file_that_does_not_read_is_an_error_never_no_lock() {
        let home =
            std::env::temp_dir().join(format!("gruntas-kept-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&home).unwrap();
        assert!(
            Kept::read(&home).is_ok_and(|k| !k.locks.on()),
            "none yet is no lock"
        );
        for damaged in [&b""[..], b"{\"locks\":", b"null", b"[]", b"{}", b"{\"locks\":{\"machines\":7}}", br#"{"seen":{"requests":[]},"locks":{},"approvalKeys":0,"record":{},"recordRevision":0}"#] {
            std::fs::write(home.join(FILE), damaged).unwrap();
            assert!(Kept::read(&home).is_err(), "{:?} reads as an error", String::from_utf8_lossy(damaged));
        }
        let kept = Kept {
            locks: Locks {
                machines: vec![Default::default()],
            },
            ..Kept::default()
        };
        kept.write(&home).unwrap();
        assert_eq!(
            Kept::read(&home).unwrap().locks,
            kept.locks,
            "what is written reads back"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The security review: once this machine kept the file, its loss
    /// (a stray rm, a home restored without it) is an error, never
    /// nothing taken and no lock; and the error suggests no deletion.
    #[test]
    fn a_kept_file_gone_is_an_error_never_a_fresh_start() {
        let home =
            std::env::temp_dir().join(format!("gruntas-kept-{}-{}", std::process::id(), line!()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        assert!(Kept::read(&home).is_ok(), "never kept: none yet");
        Kept::default().write(&home).unwrap();
        assert!(home.join(WRITTEN).exists(), "the marker is written with it");
        std::fs::remove_file(home.join(FILE)).unwrap();
        let said = Kept::read(&home).unwrap_err();
        assert!(
            said.contains("is gone")
                && said.contains("restore it")
                && !said.contains("remove")
                && !said.contains("delete"),
            "{said}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
