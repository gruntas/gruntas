//! Adding a device by a short code (R-E2E-3; canon, engineering/devices.md
//! → Adding a device): `gruntas machines add` on a device already on the
//! person's list (A), `gruntas sync join` on the new machine (B). The crypto
//! is `gruntas_client::pairing` and `device_chain`; this is the command line
//! around them and the registry's mailbox between them.
//!
//! What A seals to B once the person has said yes, built and checked in
//! `gruntas_client::pairing_payload`, is the whole signed chain with the new
//! `add` entry on its end, the user key wrapped to B, and A's signing key.
//! B trusts it because the pairing authenticated it, not because the
//! registry served it, and keeps nothing until the chain verifies from seq
//! 0 and its last entry adds exactly B's keys, signed by A. A posts the
//! entry and the wrap once B has acked — and also once the reply has gone
//! out and B never acks: the reply carries the user key, so a machine that
//! may hold it is put on the list, where `gruntas machines remove` can take it
//! off and rotate the key away from it, rather than left holding the key
//! where nothing can see it. devices.md states the same rule; a reply
//! that never went out posts nothing.
//!
//! **After any failure on B, the code is gone.** A step that fails, a
//! refusal, a timeout, a dropped connection — B ends the pairing, tells the
//! person to get a new code from A, and never starts again with the typed
//! string: each start gives a registry posing as A one more guess. Nothing
//! is retried on B. A, whose side holds no guess, reads the pairing back
//! after a step whose answer was lost rather than sending the step again,
//! since a step sent twice is out of turn and ends the pairing.
//!
//! B's side, from the hello to the claim, is `gruntas_client::pairing_join`,
//! which holds every client to these rules; the CLI supplies its mailbox.
//!
//! What B cannot stop is the person typing the same code into a second
//! `gruntas sync join`: A's screen still shows it, and a registry that ended
//! B's first run gets another guess from the second. So B says a code works
//! once and to get a new one from the other device. The typed line itself
//! is wiped once parsed; the line editor's own buffer is not, as crypto.md
//! accepts for the recovery kit.
//!
//! Both commands need a person at a terminal: an agent told to run `gruntas
//! devices add` must not hand a stranger's machine every session. Debug
//! builds let the test suite stand in for the person
//! (`GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL=1`, and the code on stdin); a
//! release build has no such path.

use super::Ctx;
use super::sync::{device_name, keyed_client, keystore, printable};
use crate::output::Format;
use crate::output::problem::{Problem, Question};
use crate::output::ui::Glyph;
use gruntas_api::sync::{ListPost, Pairing, PairingRequestState, PairingStep};
use gruntas_api::{Client, Error, fail};
use gruntas_client::device_chain::{Action, Chain, Change, Entry, Kind, SignedEntry, Subject};
use gruntas_client::e2e::{self, DeviceId, DeviceKey, DeviceSigner, SigningKey};
use gruntas_client::keystore::{Keystore, Slot};
use gruntas_client::pairing::{self, Binding, NewDevice, PairA, PairingCode, PeerKind};
use gruntas_client::pairing_join::{self, Field, JoinFailed, Mailbox};
use gruntas_client::pairing_payload;
use gruntas_client::user_key::UserKeys;
use serde_json::json;
use std::time::{Duration, Instant};

/// How often A reads the pairing while it waits for B: a person is walking
/// between two machines. B waits by `pairing_join::Timing::default()`, the
/// same 500 ms and ten minutes.
const POLL: Duration = Duration::from_millis(500);
/// How long A waits for B: the registry's ten minutes.
const WAIT: Duration = Duration::from_secs(10 * 60);

fn unattended(ctx: &Ctx) -> bool {
    cfg!(debug_assertions) && ctx.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL") == "1"
}

pub(super) fn terminal(ctx: &Ctx, refused: &str) -> Result<(), Error> {
    need_person(ctx, Problem::new("confirmation_required", refused))
}

/// `refused` unless a person is at the terminal, or a debug build's test
/// suite stands in for one.
fn need_person(ctx: &Ctx, refused: Problem) -> Result<(), Error> {
    if unattended(ctx) || (ctx.io.stdin_tty && ctx.io.err_tty) {
        return Ok(());
    }
    Err(refused.into())
}

/// Off a terminal, a command here is refused: `what` needs a person,
/// `why` says why.
fn off_terminal(what: &str, why: &str) -> Problem {
    Problem::new(
        "confirmation_required",
        format!("{what} needs a person at a terminal"),
    )
    .why(why)
}

/// The command that removes the machine `name`, one shell word whatever it
/// holds (`shell::operand`): a peer's name rides in a command the person,
/// or a script reading `fix_command`, runs as it is.
fn remove_command(name: &str) -> String {
    format!(
        "gruntas machines remove {}",
        gruntas_client::shell::operand(name)
    )
}

/// This machine is not one of the person's yet: nothing to add with.
fn set_up_first() -> Error {
    Problem::new(
        "no_user_key",
        "This machine is not one of your machines yet",
    )
    .why("Set it up, or add it from one of your machines")
    .fix("To set it up", "gruntas")
    .into()
}

/// This machine was taken off the person's machines.
fn removed_here() -> Error {
    Problem::new(
        "device_removed",
        "This machine was removed from your machines",
    )
    .fix("To add it again", "gruntas")
    .into()
}

fn now() -> u64 {
    jiff::Timestamp::now().as_second().max(0) as u64
}

/// What a person calls this machine's OS on the prompt A shows.
pub(super) fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "freebsd" => "FreeBSD",
        other => other,
    }
}

/// `s` cut to at most `max` bytes, on a character boundary.
pub(super) fn clip(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim().to_string()
}

fn signer(
    store: &Keystore,
    device: &DeviceKey,
) -> Result<
    (
        SigningKey,
        std::sync::Arc<dyn gruntas_api::client::RequestSigner>,
    ),
    Error,
> {
    let signing = store
        .signing_key()
        .map_err(|e| fail("sync_setup_failed", e))?;
    let copy = SigningKey::from_secret(&*signing.secret_bytes())
        .map_err(|e| fail("sync_setup_failed", e.0))?;
    Ok((signing, DeviceSigner::new(device.id(), copy).shared()))
}

fn entries(list: &gruntas_api::sync::DeviceList) -> Result<Vec<SignedEntry>, Error> {
    let bad = || {
        Error::from(Problem::new(
            "device_list_invalid",
            "The list of your machines came back unreadable, nothing changed",
        ))
    };
    list.entries
        .iter()
        .map(|e| {
            SignedEntry::from_parts(
                e2e::unhex(&e.entry).ok_or_else(bad)?,
                &e2e::unhex(&e.signatures).ok_or_else(bad)?,
            )
            .map_err(|e| fail("device_list_invalid", e.0))
        })
        .collect()
}

fn hex(b: &[u8]) -> String {
    e2e::hex(b)
}

/// Whether the person pressed ^C while `devices add` waits: the wait stops,
/// and the pairing is ended on the registry rather than left open for its
/// ten minutes.
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// ^C noted rather than fatal while it lives, and fatal again after.
struct Interrupts;

impl Interrupts {
    fn catch() -> Interrupts {
        INTERRUPTED.store(false, std::sync::atomic::Ordering::SeqCst);
        // SAFETY: the handler only stores to an atomic, which is
        // async-signal-safe.
        #[cfg(unix)]
        unsafe {
            libc::signal(
                libc::SIGINT,
                on_interrupt as extern "C" fn(libc::c_int) as libc::sighandler_t,
            );
        }
        Interrupts
    }
}

impl Drop for Interrupts {
    fn drop(&mut self) {
        // SAFETY: restoring the default disposition.
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
        }
    }
}

fn interrupted() -> bool {
    INTERRUPTED.load(std::sync::atomic::Ordering::SeqCst)
}

/// A reads the pairing until `field` has arrived. A pairing that ended, or
/// the window closing, is the failure `failed` names. A's side holds no
/// guess, so a read the network lost is only a read, asked again until the
/// window closes. B's wait, which ends at any failure, is
/// `gruntas_client::pairing_join`'s.
fn wait_for(
    client: &Client,
    id: &str,
    field: Field,
    failed: &dyn Fn(Option<Error>) -> Error,
) -> Result<Vec<u8>, Error> {
    wait_until(client, id, field, failed, Instant::now() + WAIT)
}

/// `wait_for`, until `deadline`.
fn wait_until(
    client: &Client,
    id: &str,
    field: Field,
    failed: &dyn Fn(Option<Error>) -> Error,
    deadline: Instant,
) -> Result<Vec<u8>, Error> {
    let _waited = super::journey::waiting();
    loop {
        let p = match client.show_pairing(id) {
            Ok(p) => p,
            Err(e) if e.status == 0 && Instant::now() <= deadline && !interrupted() => {
                std::thread::sleep(POLL);
                continue;
            }
            Err(e) => return Err(failed(Some(e))),
        };
        if let Some(b) = field.blob(&p) {
            return Ok(b);
        }
        if p.state == "dead" || Instant::now() > deadline || interrupted() {
            return Err(failed(None));
        }
        std::thread::sleep(POLL);
    }
}

// ------------------------------------------------------------ A: devices add

/// `gruntas machines add` off a terminal: what and why.
const ADD_OFF_TERMINAL: (&str, &str) = (
    "gruntas machines add",
    "It hands your key to another machine, so run it in one",
);

/// A: shows a code, waits for the new machine, checks its confirmation,
/// asks the person and sends the reply. Once the reply, which carries the
/// user key, has gone out, posts the new machine's `add` entry and the user
/// key wrapped to it whether or not the machine acknowledges, so a machine
/// that may hold the key is listed and can be removed; with no ack it ends
/// the pairing and fails `pairing_unconfirmed`, the machine listed. A
/// pairing that ends before the reply posts nothing.
pub(super) fn add(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let mut typed = None;
    match args {
        [] => {}
        // The code a new machine shows, as it shows it (D13, D21): A's side
        // of the pairing with it, from a terminal here.
        [code] if shown_code(code) => typed = PairingCode::parse(code),
        #[cfg(unix)]
        [host] => return super::way_a::add(ctx, host),
        #[cfg(not(unix))]
        [_] => {
            return Err(Problem::new(
                "unsupported_os",
                "gruntas machines add <host> runs on Linux and macOS",
            )
            .why("On Windows, run it in WSL")
            .into());
        }
        _ => {
            return Err(Problem::new(
                "bad_argument",
                "gruntas machines add takes one host at most",
            )
            .why("With a host it adds the machine there over ssh, with none it shows a code")
            .into());
        }
    }
    let Added { name, os, next, .. } = add_by(ctx, None, typed)?;
    let seq = next.head().seq;
    let summary = format!("Added. '{name}' ({os}) syncs in every workspace you're a member of.");
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "name": name, "os": os, "seq": seq }), summary)
}

/// What `gruntas telegram` changes about `devices add` (the Telegram
/// spec, D6): the pairing is opened under `session`, which the QR's link
/// carries to the Mini App; the code is shown beside it, and never put in
/// a link.
pub(super) struct Telegram {
    pub session: String,
    /// The link the QR carries: `https://t.me/gruntas_bot?startapp=<session>`.
    pub link: String,
    /// The QR, drawn for the terminal.
    pub qr: String,
    /// The Telegram devices' names already listed: the Mini App takes another.
    pub taken: Vec<String>,
}

/// A device added: what `gruntas telegram` goes on from.
pub(super) struct Added {
    pub client: Client,
    pub pairing: String,
    pub user: String,
    pub device: DeviceId,
    pub name: String,
    pub os: String,
    /// The list with the new device on it, as posted.
    pub next: Chain,
}

/// A code as a new machine shows it, `K7QF-9M3X`: upper case, its dash in
/// the middle. Anything else is an address, so a host of eight letters is
/// never read as a code.
pub(super) fn shown_code(s: &str) -> bool {
    s.len() == 9
        && s.as_bytes()[4] == b'-'
        && s.bytes()
            .all(|b| b == b'-' || b.is_ascii_uppercase() || b.is_ascii_digit())
        && PairingCode::parse(s).is_some()
}

/// `devices add`, or with `tg` `gruntas telegram`'s pairing: see `add`.
pub(super) fn add_with(ctx: &mut Ctx, tg: Option<&Telegram>) -> Result<Added, Error> {
    add_by(ctx, tg, None)
}

/// `add_with`, or with `typed` A's side run with the code the new machine
/// shows (`gruntas machines add <code>`): typed by the person at this
/// terminal, never an agent's (D21), so an agent holding a terminal is
/// refused too.
fn add_by(
    ctx: &mut Ctx,
    tg: Option<&Telegram>,
    typed: Option<PairingCode>,
) -> Result<Added, Error> {
    let (what, why) = if tg.is_some() {
        TELEGRAM_OFF_TERMINAL
    } else {
        ADD_OFF_TERMINAL
    };
    if typed.is_some() {
        let person = unattended(ctx) || super::origin::of(ctx) == super::origin::Origin::Person;
        if !person {
            return Err(
                Problem::new("needs_a_person", "A code is typed by you, at a terminal")
                    .why("The new machine shows it for you alone")
                    .fix("In a terminal here, run", "gruntas machines add <code>")
                    .into(),
            );
        }
    }
    need_person(ctx, off_terminal(what, why))?;
    // ^C from here on ends the pairing rather than leaving it open.
    let interrupts = Interrupts::catch();
    let store = keystore(ctx)?;
    let device = store
        .device()
        .map_err(|e| fail("sync_setup_failed", e))?
        .ok_or_else(set_up_first)?;
    if store
        .user_keys()
        .map_err(|e| fail("sync_setup_failed", e))?
        .is_none()
    {
        return Err(set_up_first());
    }
    if store
        .device_list()
        .map_err(|e| fail("sync_setup_failed", e))?
        .is_none()
    {
        return Err(set_up_first());
    }
    let (signing, shared) = signer(&store, &device)?;
    let client = keyed_client(ctx, "gruntas machines add")?.signed_by(shared);

    let (served_entries, chain, keys) = current_list(&store, &client, &device)?;
    if !chain
        .devices()
        .iter()
        .any(|d| d.id() == device.id() && d.kind == Kind::Device)
    {
        return Err(removed_here());
    }

    let verified = client.verify_key()?;
    let (user, account) = (verified.user_id, verified.email);
    let is_typed = typed.is_some();
    let a = match typed {
        Some(code) => PairA::typed(user.clone(), device.id(), code),
        None => PairA::new(PeerKind::SamePersonDevice, user.clone(), device.id()),
    }
    .map_err(|e| fail("pairing_failed", e.0))?;
    let opened = match tg {
        Some(t) => client.open_telegram_pairing(&t.session, &t.taken)?,
        None => client.open_pairing()?,
    };
    let id = opened.id.clone();
    // Up to the reply, anything that goes wrong ends the pairing on the
    // registry too, so the new machine hears it at once, and adds nothing.
    let sealed = match seal_reply(
        ctx,
        &client,
        &id,
        a,
        (&chain, served_entries),
        (&keys, &account, &user),
        (&device, &signing),
        tg,
        is_typed,
    ) {
        Ok(sealed) => sealed,
        Err(e) => {
            let _ = client.end_pairing();
            return Err(e);
        }
    };
    // The reply went out with the user key in it: from here on the entry is
    // posted whatever B does, so a machine that may hold the key is listed.
    let acked = wait_for(&client, &id, Field::JoinerAck, &a_failed).and_then(|ack| {
        sealed
            .await_ack
            .receive_ack(&ack)
            .map_err(|_| a_failed(None))
    });
    if acked.is_err() {
        let _ = client.end_pairing();
    }
    let posted = post_add(&client, &sealed.batch);
    drop(interrupts);
    let (name, os) = (sealed.name, sealed.os);
    match (&acked, posted) {
        (Ok(_), Ok(())) => {}
        (Err(_), Ok(())) => {
            let _ = store.save_device_list(&sealed.entries);
            return Err(Problem::new(
                "pairing_unconfirmed",
                format!("'{name}' was sent your key, and never said it got it"),
            )
            .why("It is listed, so you can remove it and change your key")
            .fix("To remove it", remove_command(&name))
            .into());
        }
        (_, Err(e)) => {
            return Err(Problem::new("pairing_unconfirmed", format!("'{name}' was sent your key, and could not be listed"))
                .why("It may hold your key without being one of your machines. The next removal changes your key")
                .fix("To check", "gruntas machines")
                .data("cause", e.code())
                .into());
        }
    }
    store
        .save_device_list(&sealed.entries)
        .map_err(|e| fail("sync_setup_failed", e))?;
    if let Ok(paired) = &acked {
        let _ = keep_approver_pin(ctx, &user, &device, &signing, paired, &name);
        // The pin travels to the person's other machines now (D9); one
        // that can't be published yet is published by this machine's host
        // at its next refresh (`add_link::learn`), and counts here meanwhile.
        #[cfg(all(feature = "harness", unix))]
        if let Ok(home) = gruntas_api::home::get() {
            let w = gruntas_harness::sync::add_link::Writer {
                api: &client,
                person: &user,
                keys: &keys,
                chain: &sealed.next,
                device: device.id(),
                signing: &signing,
            };
            let _ = gruntas_harness::sync::add_link::publish_own(&w, &home);
        }
    }
    Ok(Added {
        client,
        pairing: id,
        user,
        device: sealed.device,
        name,
        os,
        next: sealed.next,
    })
}

/// A first-ever machine's pairing of the browser that signed it in (the
/// onboarding-link spec, D12): registered as the first machine, it opens
/// today's pairing on its key and runs A's side under its own add link's
/// code, which only the browser that read the link's fragment holds, so the
/// code is the consent and nothing is asked. Only a browser is added
/// (`PairA::first_browser`), and the approval key its pairing carries is
/// pinned here at once, with the pairing as its witness (D9: the first
/// browser is pinned automatically). The browser's messages are waited for
/// until `until`, the end of the code's life. Answers the client's name as
/// the list shows it, and whether its approval key was kept.
pub(super) fn first_browser(
    ctx: &mut Ctx,
    token: &str,
    code: &str,
    until: Instant,
) -> Result<(String, bool), Error> {
    let code = PairingCode::parse(code)
        .ok_or_else(|| fail("pairing_failed", "the kept code does not read"))?;
    let store = keystore(ctx)?;
    let device = store
        .device()
        .map_err(|e| fail("sync_setup_failed", e))?
        .ok_or_else(set_up_first)?;
    let (signing, shared) = signer(&store, &device)?;
    let client =
        Client::new(&gruntas_api::base_url_for(ctx.f.dev, ctx.io.env), token).signed_by(shared);
    let (served_entries, chain, keys) = current_list(&store, &client, &device)?;
    // Only a first machine: a list with any other device on it was not
    // started here, and its browsers are added at a terminal.
    if chain
        .devices()
        .iter()
        .any(|d| d.id() != device.id() && d.kind != Kind::Recovery)
    {
        return Err(fail(
            "pairing_failed",
            "this machine is not the only one on the list",
        ));
    }
    let verified = client.verify_key()?;
    let (user, account) = (verified.user_id, verified.email);
    let a = PairA::first_browser(user.clone(), device.id(), code)
        .map_err(|e| fail("pairing_failed", e.0))?;
    let opened = client.open_pairing()?;
    let id = opened.id.clone();
    let sealed = match exchange(
        ctx,
        &client,
        &id,
        a,
        (&chain, served_entries),
        (&keys, &account, &user),
        (&device, &signing),
        until,
        false,
        &mut |_, _, _, _, _| Ok(()),
    ) {
        Ok(sealed) => sealed,
        Err(e) => {
            let _ = client.end_pairing();
            return Err(e);
        }
    };
    let acked = wait_until(
        &client,
        &id,
        Field::JoinerAck,
        &a_failed,
        until.max(Instant::now() + Duration::from_secs(60)),
    )
    .and_then(|ack| {
        sealed
            .await_ack
            .receive_ack(&ack)
            .map_err(|_| a_failed(None))
    });
    if acked.is_err() {
        let _ = client.end_pairing();
    }
    // Listed whether or not it acknowledged: the reply carried the user key.
    post_add(&client, &sealed.batch)?;
    store
        .save_device_list(&sealed.entries)
        .map_err(|e| fail("sync_setup_failed", e))?;
    let paired = acked?;
    let name = sealed.name.clone();
    let kept = keep_approver_pin(ctx, &user, &device, &signing, &paired, &name);
    #[cfg(all(feature = "harness", unix))]
    if let Ok(home) = gruntas_api::home::get() {
        let w = gruntas_harness::sync::add_link::Writer {
            api: &client,
            person: &user,
            keys: &keys,
            chain: &sealed.next,
            device: device.id(),
            signing: &signing,
        };
        let _ = gruntas_harness::sync::add_link::publish_own(&w, &home);
    }
    Ok((name, kept))
}

/// pairing (onboarding spec D9): the key pinned, signed by this machine
/// with the pairing as its witness, and kept in the global config
/// (`add_machine::SIGNED_PINS_KEY`) beside the pins kept, replacing an
/// earlier one of that browser. Nothing for a machine, or a browser that
/// carried no key. The pin is the browser's only way to approve an add, so
/// a pin that can't be kept is said, and the pairing stands. Pins kept that
/// don't read are left as they are, never written over. `name` is the
/// client's, as the list now shows it.
fn keep_approver_pin(
    ctx: &mut Ctx,
    user: &str,
    device: &DeviceKey,
    signing: &SigningKey,
    paired: &pairing::Paired,
    name: &str,
) -> bool {
    use gruntas_client::add_machine::{self, Pin, PinWitness, SIGNED_PINS_KEY};
    let (Some(fingerprint), Kind::Browser) = (paired.approval(), paired.device().kind) else {
        return false;
    };
    let listed = gruntas_client::approval::Listed {
        device: paired.device().id(),
        name: paired.device().name.clone(),
        fingerprint,
    };
    let kept = add_machine::pin(
        user,
        &device.id(),
        signing,
        &listed,
        PinWitness::Paired(paired),
    )
    .and_then(|pin| {
        let path = crate::config::global_path().map_err(|e| e.to_string())?;
        let mut unread = None;
        crate::config::edit(&path, |raw| {
            match Pin::read_kept(raw.get(SIGNED_PINS_KEY)) {
                Ok(kept) => {
                    let mut pins: Vec<Pin> = kept
                        .into_iter()
                        .filter(|p| p.device != pin.device)
                        .collect();
                    pins.push(pin);
                    raw.insert(
                        SIGNED_PINS_KEY.into(),
                        serde_json::to_value(pins).unwrap_or_default(),
                    );
                }
                Err(e) => unread = Some(e),
            }
        })?;
        unread.map_or(Ok(()), Err)
    });
    if kept.is_err() {
        let _ = writeln!(
            ctx.io.stderr,
            "{}",
            approver_unkept(ctx.colour, name).join("\n")
        );
    }
    kept.is_ok()
}

/// What `devices add` says when the client it added can't be made an
/// approver here: the client's name, why, and the one way on, which is to
/// add it again (removed first: a client paired once can't pair again).
fn approver_unkept(colour: bool, name: &str) -> Vec<String> {
    use crate::output::ui::{hint_lines, wrap};
    let quoted = format!("'{}'", gruntas_client::board::sanitise(name, 56));
    let mut lines = wrap(
        &format!("{quoted} can't approve new machines yet"),
        72,
        &format!("{} ", Glyph::Warn.paint(colour)),
        "  ",
    );
    lines.extend(wrap(
        "This machine couldn't save its approval key.",
        72,
        "  ",
        "  ",
    ));
    lines.extend(hint_lines(
        colour,
        "To add it again, remove it first",
        &remove_command(name),
    ));
    lines
}

/// What a listed machine adds another with: its keys, its keyed and
/// signed client, and the registry's current list, verified from its pin,
/// with the user keys at the generation it leaves current (way A).
pub(super) struct Adder {
    pub store: Keystore,
    pub client: Client,
    pub device: DeviceKey,
    pub signing: SigningKey,
    pub entries: Vec<SignedEntry>,
    pub chain: Chain,
    pub keys: UserKeys,
}

/// This machine as an `Adder`, or why it cannot add anyone.
pub(super) fn adder(ctx: &Ctx) -> Result<Adder, Error> {
    let store = keystore(ctx)?;
    let device = store
        .device()
        .map_err(|e| fail("sync_setup_failed", e))?
        .ok_or_else(set_up_first)?;
    if store
        .user_keys()
        .map_err(|e| fail("sync_setup_failed", e))?
        .is_none()
        || store
            .device_list()
            .map_err(|e| fail("sync_setup_failed", e))?
            .is_none()
    {
        return Err(set_up_first());
    }
    let (signing, shared) = signer(&store, &device)?;
    let client = keyed_client(ctx, "gruntas machines add <host>")?.signed_by(shared);
    let (entries, chain, keys) = current_list(&store, &client, &device)?;
    if !chain
        .devices()
        .iter()
        .any(|d| d.id() == device.id() && d.kind == Kind::Device)
    {
        return Err(removed_here());
    }
    Ok(Adder {
        store,
        client,
        device,
        signing,
        entries,
        chain,
        keys,
    })
}

/// `gruntas telegram` off a terminal: what and why.
const TELEGRAM_OFF_TERMINAL: (&str, &str) = (
    "gruntas telegram",
    "It hands your key to a client, so run it in one",
);

/// What the host daemon opens a pairing for a new machine with: this
/// machine's keys and its list, read as `gruntas machines add` reads them — a
/// machine not on the list has nothing to add anyone with, and the list is
/// the registry's current one, verified from this machine's pin.
#[cfg(unix)]
pub(super) fn introducer(ctx: &Ctx) -> Result<gruntas_harness::sync::introduce::Introducer, Error> {
    let store = keystore(ctx)?;
    let device = store
        .device()
        .map_err(|e| fail("sync_setup_failed", e))?
        .ok_or_else(set_up_first)?;
    if store
        .user_keys()
        .map_err(|e| fail("sync_setup_failed", e))?
        .is_none()
        || store
            .device_list()
            .map_err(|e| fail("sync_setup_failed", e))?
            .is_none()
    {
        return Err(set_up_first());
    }
    let (signing, shared) = signer(&store, &device)?;
    let client = keyed_client(ctx, "a pairing for a new machine")?.signed_by(shared);
    let (entries, chain, keys) = current_list(&store, &client, &device)?;
    // The list this machine keeps as its pin, taken up to the new entry once
    // it is posted, as `devices add` does.
    let keep: gruntas_harness::sync::introduce::Keep =
        Box::new(move |entries| store.save_device_list(entries).map(|_| ()));
    let home =
        gruntas_api::home::dir(ctx.io.env).map_err(|e| fail("sync_setup_failed", e.to_string()))?;
    Ok(gruntas_harness::sync::introduce::Introducer {
        api: std::sync::Arc::new(client),
        keys,
        chain,
        entries,
        device: device.id(),
        key: device,
        signing,
        keep: Some(keep),
        home: Some(home),
    })
}

/// The device list as the registry has it now, kept only if it extends
/// this machine's pin (a shorter, forked or started-over list is refused),
/// and this machine's user keys caught up to the generation it leaves
/// current. What a device wraps to or seals under is this, never the list
/// it kept from before, which a removal it slept through has left behind:
/// a registry that cannot be reached is a refusal, not a fall back to it.
pub(super) fn current_list(
    store: &Keystore,
    client: &Client,
    device: &DeviceKey,
) -> Result<(Vec<SignedEntry>, Chain, UserKeys), Error> {
    let served = client.device_list_all().map_err(|mut e| {
        e.body.insert(
            "fix".into(),
            json!("Your machines could not be listed, so nothing was sent. Try again in a moment"),
        );
        e
    })?;
    let served = entries(&served)?;
    let chain = store
        .save_device_list(&served)
        .map_err(|e| fail("device_list_refused", e))?;
    let keys = caught_up(store, client, &chain, device)?;
    Ok((served, chain, keys))
}

/// This device's user keys at the generation the verified chain leaves
/// current. A device a rotation left behind takes up the newer generation
/// here, as every device does (`UserKeys::adopt`): its wrap must open to the
/// id the chain names, and lead back down to the key it holds. Every older
/// generation is then held to the chain's ids too (`verified_by`).
pub(super) fn caught_up(
    store: &Keystore,
    client: &Client,
    chain: &Chain,
    device: &DeviceKey,
) -> Result<UserKeys, Error> {
    let setup = |e: String| fail("sync_setup_failed", e);
    let held = store.user_keys().map_err(setup)?.ok_or_else(|| {
        Error::from(
            Problem::new("no_user_key", "This machine holds no key to your sessions")
                .fix("To set it up", "gruntas"),
        )
    })?;
    if held.newest().generation() < chain.generation() {
        let behind = || {
            Error::from(
                Problem::new(
                    "user_key_behind",
                    "This machine has no copy of your current key",
                )
                .why("It may have been removed")
                .fix("To check", "gruntas machines"),
            )
        };
        let served = client.user_key()?;
        let g = chain.generation();
        let wrap = served
            .wraps
            .iter()
            .find(|w| w.generation == g)
            .and_then(|w| e2e::unhex(&w.wrapped_key))
            .ok_or_else(behind)?;
        let links = served
            .generations
            .iter()
            .filter(|x| !x.wrapped_previous.is_empty())
            .filter_map(|x| e2e::unhex(&x.wrapped_previous));
        let adopted = UserKeys::adopt(held.newest(), &wrap, g, chain.key_id(), device, links)
            .map_err(|e| fail("user_key_refused", e.0))?;
        store.save_user_keys(&adopted).map_err(setup)?;
    }
    let keys = store
        .user_keys()
        .map_err(setup)?
        .ok_or_else(|| setup("the user keys went missing".into()))?;
    keys.verified_by(chain)
        .map_err(|e| fail("user_key_refused", e.0))
}

fn a_failed(e: Option<Error>) -> Error {
    let p = Problem::new("pairing_failed", "Nothing was added, the code is spent")
        .why("It ended before the new machine was added")
        .fix("For a new code", "gruntas machines add");
    match e {
        Some(e) => p.data("cause", e.code()).into(),
        None => p.into(),
    }
}

/// One of A's steps, sent once. When its answer is lost, the pairing is
/// read back: the step landed if it holds what was sent, and the pairing is
/// over otherwise — sending it again would be out of turn.
fn a_step(
    client: &Client,
    id: &str,
    step: PairingStep,
    field: Field,
    message: &[u8],
) -> Result<(), Error> {
    match client.pairing_step(step, message) {
        Ok(_) => Ok(()),
        Err(e) if e.status == 0 => match client.show_pairing(id) {
            Ok(p) if field.blob(&p).as_deref() == Some(message) => Ok(()),
            _ => Err(a_failed(Some(e))),
        },
        Err(e) => Err(a_failed(Some(e))),
    }
}

/// The reply, sent once. It carries the user key, so when its answer is
/// lost and the read-back fails too, nobody can say it did not land: it is
/// taken as sent, and A goes on to the ack and the post, which list a
/// machine that may hold the key. Only a refusal, or a read-back that shows
/// it did not land, ends the pairing with nothing added.
fn send_reply(client: &Client, id: &str, reply: &[u8]) -> Result<(), Error> {
    match client.pairing_step(PairingStep::Reply, reply) {
        Ok(_) => Ok(()),
        // Lost on the way back, or a gateway's answer, which may come after
        // the registry stored it: either way it may have landed.
        Err(e) if matches!(e.status, 0 | 502..=504) => match client.show_pairing(id) {
            Ok(p) if Field::SealedReply.blob(&p).as_deref() != Some(reply) => {
                Err(a_failed(Some(e)))
            }
            _ => Ok(()),
        },
        Err(e) => Err(a_failed(Some(e))),
    }
}

/// The list A verified: the chain, and its entries as served.
type Verified<'a> = (&'a Chain, Vec<SignedEntry>);

/// A's side once the reply is out: what it posts, the chain it leaves,
/// and the wait for B's ack.
struct Sealed {
    batch: gruntas_client::device_chain::Batch,
    /// The whole list with the new entry on its end, to keep once posted.
    entries: Vec<SignedEntry>,
    next: Chain,
    await_ack: gruntas_client::pairing::AwaitAck,
    device: DeviceId,
    name: String,
    os: String,
}

/// From the hello to the reply: B's confirmation checked before anything
/// else, a browser's added only once the person says yes (a machine's with
/// no question: the code was the consent), then the reply sealed and sent.
#[allow(clippy::too_many_arguments)]
fn seal_reply(
    ctx: &mut Ctx,
    client: &Client,
    id: &str,
    a: PairA,
    (chain, all): Verified<'_>,
    (keys, account, person): (&UserKeys, &str, &str),
    (device, signing): (&DeviceKey, &SigningKey),
    tg: Option<&Telegram>,
    typed: bool,
) -> Result<Sealed, Error> {
    match tg {
        // The code is the new machine's: nothing to show but the wait.
        None if typed => {
            let line = crate::output::ui::facts(
                ctx.colour,
                &[
                    "Waiting for the machine showing that code",
                    "Ctrl-C to stop",
                ],
            );
            let _ = writeln!(ctx.io.stderr, "{line}");
        }
        // The link carries the session's id alone: the code is typed.
        Some(t) => {
            let _ = writeln!(
                ctx.io.stderr,
                "Pair your phone from Telegram\n{}\nScan this with your phone's camera, or open {}\nThen type this code in the Gruntas Mini App:\n  Code: {}          valid 10 minutes, once\nWaiting…",
                t.qr,
                t.link,
                a.code()
            );
        }
        // The answer first, the code; then the one next action, on the
        // new machine, and the other way to add one (CLI language D1).
        None => {
            use crate::output::ui::{facts, hint_lines};
            let c = ctx.colour;
            let mut lines = vec![facts(
                c,
                &[
                    format!("Code: {}", a.code()).as_str(),
                    "for the new machine",
                    "once, within 10 minutes",
                ],
            )];
            lines.extend(hint_lines(
                c,
                "On the new machine, run this, then type the code",
                "gruntas",
            ));
            lines.extend([
                "  Or add one over ssh from here:".to_string(),
                "    gruntas machines add <host>".to_string(),
            ]);
            lines.push(format!(
                "  {}",
                facts(c, &["Waiting for it", "Ctrl-C to stop"])
            ));
            let _ = writeln!(ctx.io.stderr, "{}", lines.join("\n"));
        }
    }
    let _ = ctx.io.stderr.flush();
    let me = device.id();
    let mut consent = |ctx: &mut Ctx,
                       new: &NewDevice,
                       name: &str,
                       os: &str,
                       approver: bool|
     -> Result<(), Error> {
        if tg.is_some() && new.kind != Kind::Browser {
            return Err(Problem::new(
                "pairing_failed",
                "A machine answered, not the Mini App, nothing was added",
            )
            .fix("For a new code", "gruntas telegram")
            .into());
        }
        // The one question before a client gets the key (D6): only a yes adds
        // it. Enter alone asks again; no, Esc and Ctrl-C add nothing. The name
        // is never clipped here, so a suffix it was given is seen; the OS is.
        let (shown, os_shown) = (
            gruntas_client::board::sanitise(name, pairing::MAX_NAME),
            gruntas_client::board::sanitise(os, 16),
        );
        // The line before the question is the pin's only witness (D9): when
        // it can't be shown, no yes is taken.
        let shown_err = |e: std::io::Error| {
            Error::from(
                Problem::new(
                    "pairing_failed",
                    "The question could not be shown, nothing was added",
                )
                .why(format!("Writing to the terminal failed: {e}")),
            )
        };
        if tg.is_some() {
            // The Mini App's pairing may carry an approval key, which this
            // machine pins on the yes (D9), so the question says what it grants.
            if approver {
                writeln!(ctx.io.stderr, "{}", browser_approves().join("\n")).map_err(shown_err)?;
            }
            if !ask(ctx, &format!("Add the client \"{shown}\" ({os_shown})?"))? {
                return Err(
                    Problem::new("selection_cancelled", "Not added, nothing changed")
                        .why("The client got no key")
                        .into(),
                );
            }
        } else if new.kind == Kind::Browser {
            writeln!(
                ctx.io.stderr,
                "{}",
                browser_warning(ctx.colour, chain, me, approver).join("\n")
            )
            .map_err(shown_err)?;
            if !ask(ctx, &format!("Add the client '{shown}' ({os_shown})?"))? {
                return Err(
                    Problem::new("selection_cancelled", "Not added, nothing changed")
                        .why("The client got no key")
                        .into(),
                );
            }
        }
        // A machine is asked nothing (the onboarding spec, D5): the code this
        // terminal showed, typed on it, was the person's consent.
        Ok(())
    };
    exchange(
        ctx,
        client,
        id,
        a,
        (chain, all),
        (keys, account, person),
        (device, signing),
        Instant::now() + WAIT,
        typed,
        &mut consent,
    )
}

/// What a pairing asks before B gets the key: B as its MAC covered it,
/// the name and OS it will be listed under, and whether its pairing
/// carried an approval key this machine will pin (D9); an error adds
/// nothing.
type Consent<'a> = dyn FnMut(&mut Ctx, &NewDevice, &str, &str, bool) -> Result<(), Error> + 'a;

/// From B's hello to the reply, for any A: B's confirmation checked before
/// anything else, then `consent` asked with what B's MAC covered and the
/// name and OS it will be listed under, then the reply sealed and sent.
/// B's messages are waited for until `deadline`. When the code was
/// `typed` here, it is the new machine's: a wrong one's fix points there,
/// and only a machine may answer it.
#[allow(clippy::too_many_arguments)]
fn exchange(
    ctx: &mut Ctx,
    client: &Client,
    id: &str,
    a: PairA,
    (chain, mut all): Verified<'_>,
    (keys, account, person): (&UserKeys, &str, &str),
    (device, signing): (&DeviceKey, &SigningKey),
    deadline: Instant,
    typed: bool,
    consent: &mut Consent<'_>,
) -> Result<Sealed, Error> {
    let hello = wait_until(client, id, Field::JoinerMessage, &a_failed, deadline)?;
    let (await_confirm, spake) = a.receive_hello(&hello).map_err(|_| a_failed(None))?;
    a_step(
        client,
        id,
        PairingStep::Answer,
        Field::InitiatorMessage,
        &spake,
    )?;
    let confirmation = wait_until(client, id, Field::JoinerConfirmation, &a_failed, deadline)?;
    // A wrong code fails here: the pairing ends, and the person is asked
    // nothing.
    let confirmed = await_confirm.receive_confirm(&confirmation).map_err(|_| {
        let p = Problem::new(
            "pairing_failed",
            "The code did not check, nothing was added",
        )
        .why("It was mistyped, or someone else tried it");
        Error::from(if typed {
            p.fix_elsewhere("For a new code, on the new machine", "gruntas")
        } else {
            p.fix("For a new code", "gruntas machines add")
        })
    })?;
    let new = confirmed.device().clone();
    // A code typed here is a machine's: a client shows none.
    if typed && new.kind != Kind::Device {
        return Err(Problem::new(
            "pairing_failed",
            "A client answered, not a machine, nothing was added",
        )
        .fix_elsewhere("For a new code, on the new machine", "gruntas")
        .into());
    }
    // A device whose name reads like a listed one's is signed on with a
    // suffix: a machine's `-2`, `-3`… (Onboarding A's D4), a browser's
    // ` (2)`, ` (3)`… (D22), as a browser can't be renamed. The question
    // below names it as it will be listed.
    let listed: Vec<(DeviceId, String)> = chain
        .devices()
        .iter()
        .map(|d| (d.id(), d.name.clone()))
        .collect();
    let listed_as = gruntas_client::enrol::final_name(new.kind, &new.name, new.id(), &listed)
        .ok_or_else(|| {
            Error::from(
                Problem::new(
                    "device_name_taken",
                    format!(
                        "A hundred of yours are called '{}', nothing was added",
                        gruntas_client::board::sanitise(&printable(&new.name), 24)
                    ),
                )
                .why("Remove the ones you no longer use, then add it again")
                .fix("To remove one", "gruntas machines remove <name>"),
            )
        })?;
    let (name, os) = (printable(&listed_as), printable(&new.os));
    consent(ctx, &new, &name, &os, confirmed.carries_approval())?;
    if interrupted() {
        return Err(a_failed(None));
    }
    let subject = Subject {
        kind: new.kind,
        name: listed_as,
        os: new.os.clone(),
        device: new.device,
        signing: new.signing,
    };
    let (next, batch) = chain
        .batch(
            keys.newest(),
            vec![Change::Add(subject)],
            device.id(),
            signing,
            now(),
        )
        .map_err(|e| fail("device_list_refused", e.0))?;
    let wrapped = batch
        .wraps
        .iter()
        .find(|(d, _)| *d == new.id())
        .map(|(_, w)| w.clone())
        .ok_or_else(|| {
            fail(
                "device_list_refused",
                "the new device's entry carried no wrap for it",
            )
        })?;
    all.extend(batch.entries.iter().cloned());
    // A browser shows the account it joined on its approval page (onboarding
    // spec R-ONB2-13), as this pairing authenticated it.
    let account = (new.kind == Kind::Browser && !account.is_empty()).then_some(account);
    // Lock mode at this machine turns a browser's restore blob off (D11),
    // as this machine holds it (`add_link::Kept`, which B03 keeps and B10's
    // command sets).
    let restore_off = new.kind == Kind::Browser && lock_mode(ctx);
    // A machine takes the lock records this machine holds, so it is locked
    // from its first start whatever the registry withholds (D9); a browser
    // holds no lock mode of its own. A kept state that doesn't read adds
    // nothing.
    let locks = if new.kind == Kind::Device {
        carried_locks(ctx, client, keys, person, &next, &device.id(), signing)
            .map_err(|e| fail("pairing_failed", e))?
    } else {
        Vec::new()
    };
    let bytes = pairing_payload::seal(
        &all,
        keys,
        next.generation(),
        &wrapped,
        &signing.public(),
        account,
        restore_off,
        &locks,
    );
    let (await_ack, reply) = confirmed.approve(&bytes).map_err(|_| a_failed(None))?;
    send_reply(client, id, &reply)?;
    Ok(Sealed {
        batch,
        entries: all,
        next,
        await_ack,
        device: new.id(),
        name,
        os,
    })
}

/// Whether lock mode is on at this machine, as it keeps it
/// (`add_link::Kept`, beside its keys): what it says to a browser it pairs,
/// so the browser seals no restore blob (D11). Fails closed: a kept state
/// that doesn't read, or is gone once kept, reads as on, as it does for an
/// add by link.
fn lock_mode(ctx: &Ctx) -> bool {
    #[cfg(unix)]
    {
        gruntas_api::home::dir(ctx.io.env).map_or(true, |home| {
            gruntas_harness::sync::add_link::Kept::read(&home).map_or(true, |k| k.locks.on())
        })
    }
    // No machine off unix holds lock mode: the host that keeps it is unix's.
    #[cfg(not(unix))]
    {
        let _ = ctx;
        false
    }
}

/// The lock records this machine keeps (`add_link::carried`), for the
/// reply that adds a machine to carry (D9), carrying again with `signing`,
/// this machine's (`me`), a lock it holds whose signer was removed, and
/// publishing that carry with `client` and `keys`. `chain` is the list the
/// reply carries. Off unix none is kept.
pub(super) fn carried_locks(
    ctx: &Ctx,
    client: &Client,
    keys: &UserKeys,
    person: &str,
    chain: &Chain,
    me: &DeviceId,
    signing: &SigningKey,
) -> Result<Vec<gruntas_client::add_machine::LockMode>, String> {
    #[cfg(unix)]
    {
        let home = gruntas_api::home::dir(ctx.io.env).map_err(|e| e.to_string())?;
        let w = gruntas_harness::sync::add_link::Writer {
            api: client,
            person,
            keys,
            chain,
            device: *me,
            signing,
        };
        gruntas_harness::sync::add_link::carried(&w, &home)
    }
    #[cfg(not(unix))]
    {
        let _ = (ctx, client, keys, person, chain, me, signing);
        Ok(Vec::new())
    }
}

/// How a machine joining here takes the lock records its pairing reply
/// carried (`pairing_join::KeepLocks`): into what it keeps beside its keys
/// (`add_link::take_carried`), which its server reads before it serves
/// anything. Off unix no machine holds lock mode.
pub(super) fn keep_carried(ctx: &Ctx) -> Box<pairing_join::KeepLocks<'static>> {
    #[cfg(unix)]
    {
        let home = gruntas_api::home::dir(ctx.io.env).map_err(|e| e.to_string());
        Box::new(move |person, chain, locks| {
            gruntas_harness::sync::add_link::take_carried(
                home.as_ref().map_err(Clone::clone)?,
                person,
                chain,
                locks,
            )
        })
    }
    #[cfg(not(unix))]
    {
        let _ = ctx;
        Box::new(|_, _, _| Ok(()))
    }
}

/// What the person is told before a browser is added: what a client can
/// do, and, when its pairing carried an approval key this machine will
/// pin, that it can approve new machines added by a link (D9), since the
/// yes is that pin's only witness. No client records its version, and one
/// older than the `browser` kind refuses the list it finds one on and
/// stops syncing it, so every other one is named. Lines of at most 72
/// columns.
fn browser_warning(colour: bool, chain: &Chain, me: DeviceId, approver: bool) -> Vec<String> {
    use crate::output::ui::wrap;
    let can = if approver {
        format!("A client reads what your machines share and signs commands. {APPROVES}")
    } else {
        "A client reads what your machines share and signs commands.".to_string()
    };
    let mut lines = wrap(&can, 72, "  ", "  ");
    let others: Vec<String> = chain
        .devices()
        .iter()
        .filter(|d| d.kind != Kind::Recovery && d.id() != me)
        .map(|d| format!("'{}'", printable(&d.name)))
        .collect();
    if !others.is_empty() {
        let said = format!(
            "Older gruntas releases stop syncing once a client is added. These must run this release or later: {}",
            others.join(", ")
        );
        lines.extend(wrap(
            &said,
            72,
            &format!("{} ", Glyph::Warn.paint(colour)),
            "  ",
        ));
    }
    lines
}

/// What a yes grants a client whose pairing carried an approval key (D9).
const APPROVES: &str = "This one can also approve new machines you add by a link.";

/// The Mini App's question's one line before it, when its pairing carried
/// an approval key: what the yes grants, at most 72 columns.
fn browser_approves() -> Vec<String> {
    crate::output::ui::wrap(APPROVES, 72, "  ", "  ")
}

/// Posts the new device's entry and wrap, once. When the answer is lost the
/// list is read back: the post landed if the entry is on it.
fn post_add(client: &Client, batch: &gruntas_client::device_chain::Batch) -> Result<(), Error> {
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
    match client.append_device_list(&post) {
        Ok(_) => Ok(()),
        Err(e) if e.status == 0 => {
            let first = hex(&batch.entries[0].bytes);
            match client.device_list_all() {
                Ok(list) if list.entries.iter().any(|x| x.entry == first) => Ok(()),
                _ => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// The yes or no that adds a client: only the person answers it, and
/// Enter alone is no answer (`chain::ask`). Off a terminal only a debug
/// build's test stand-in answers (GRUNTAS_TEST_ANSWERS), and its answer is
/// said as the terminal would show it.
fn ask(ctx: &mut Ctx, question: &str) -> Result<bool, Error> {
    let yes = super::chain::ask(ctx, question)?;
    if unattended(ctx) {
        let _ = writeln!(
            ctx.io.stderr,
            "{} {question} [y/n] {}",
            Glyph::Ask.paint(ctx.colour),
            if yes { "yes" } else { "no" }
        );
    }
    Ok(yes)
}

// ------------------------------------------- A: the host daemon's offer

/// What the host daemon opened for a new machine that signed in
/// (R-EASE-5), shown by `gruntas machines`: its code beside the new
/// machine's name and OS (R-ONB-13), then how it ended. A machine is added
/// with no question once its code checks (D5); a server older than that,
/// which asks, is never answered from here: the person is told to restart
/// it, and it adds nothing. Only a person at a terminal is shown the code. Nothing
/// is shown when the daemon holds no offer, or none runs.
#[cfg(unix)]
pub(super) fn show_offer(ctx: &mut Ctx) {
    use gruntas_client::protocol::OfferStage;
    let ask_here = unattended(ctx) || (ctx.io.tty && ctx.io.stdin_tty && ctx.io.err_tty);
    let deadline = Instant::now() + WAIT;
    let mut said_code = false;
    loop {
        let Ok(Some(offer)) = gruntas_harness::daemon::pairing_offer(ctx.io.env, super::VERSION)
        else {
            return;
        };
        if Instant::now() > deadline {
            return;
        }
        match offer.stage {
            OfferStage::Waiting => {
                // The code goes only to a person at a terminal: an agent that
                // runs `gruntas machines` is not shown it.
                if !ask_here {
                    let _ = writeln!(
                        ctx.io.stdout,
                        "A new machine signed in to your account.\n  To see its code, in a terminal:\n    gruntas machines"
                    );
                    return;
                }
                // As the notification says it (gruntas_core::pairing_code).
                let joining = format!(
                    "{} ({}) wants to join",
                    gruntas_client::board::sanitise(&printable(&offer.name), 32),
                    printable(&offer.os)
                );
                let _ = writeln!(
                    ctx.io.stdout,
                    "{}",
                    crate::output::ui::facts(
                        ctx.colour,
                        &[joining, format!("code {}", printable(&offer.code))]
                    )
                );
                said_code = true;
                // The person walks to the new machine and types it: the
                // question comes when its checks have passed.
                let _waited = super::journey::waiting();
                loop {
                    std::thread::sleep(POLL);
                    match gruntas_harness::daemon::pairing_offer(ctx.io.env, super::VERSION) {
                        Ok(Some(o))
                            if o.stage == OfferStage::Waiting && Instant::now() < deadline => {}
                        _ => break,
                    }
                }
            }
            OfferStage::Confirm => {
                // Only a server older than D5 asks: it is not answered, so
                // it adds nothing, and the person is sent to restart it.
                let _ = writeln!(ctx.io.stdout, "{}", STALE_OFFER);
                return;
            }
            OfferStage::Added | OfferStage::Failed => {
                // Said after the question, above; a later look says how it
                // ended, for a minute.
                if !said_code {
                    let _ = writeln!(ctx.io.stdout, "{}", printable(&offer.note));
                }
                return;
            }
        }
    }
}

/// What `gruntas machines` says when the server here still asks before it
/// adds a machine: a release older than D5's, which this CLI never answers.
#[cfg(unix)]
const STALE_OFFER: &str = "A new machine is waiting, and the server here runs an older gruntas.\n  Restart it, then add the machine again:\n    gruntas server restart";

/// No host daemon where there is no unix socket: nothing to show.
#[cfg(not(unix))]
pub(super) fn show_offer(_: &mut Ctx) {}

// --------------------------------------------------------------- B: sync join

/// `gruntas` joining off a terminal: what and why.
const JOIN_OFF_TERMINAL: (&str, &str) = (
    "Joining this machine",
    "A person types the code, never an argument or a pipe",
);

/// The failure every step on B ends in: the code is used up.
fn b_failed(from: &str) -> Error {
    let from = gruntas_client::board::sanitise(from, 20);
    Problem::new("pairing_failed", "That code did not work, nothing was kept")
        .why(format!(
            "A code works once. Run this for a new one from '{from}'"
        ))
        .fix("For a new code", "gruntas")
        .into()
}

/// The code, typed at a prompt: never an argument, so it stays out of shell
/// history and process lists. A debug build's tests type it on stdin.
fn typed_code(ctx: &mut Ctx) -> Result<PairingCode, Error> {
    super::journey::record(super::journey::Event::Code);
    let typed = if unattended(ctx) {
        super::input::piped(256, false)?
    } else {
        gruntas_client::Zeroizing::new(super::input::text(
            ctx,
            &Question::text("code", "Code").person_only(),
            None,
        )?)
    };
    // Parsed once: the string is dropped here, and the code it made is
    // consumed by the one pairing it starts.
    PairingCode::parse(&typed).ok_or_else(|| {
        Problem::new("bad_pairing_code", "That is not a code, nothing was sent")
            .why("A code is 8 characters, like K7QF-9M3X")
            .into()
    })
}

/// B: signs in if it has to, finds the person's one open pairing, takes
/// the code at a prompt, and keeps the keys and the pin only once the
/// chain A sealed adds exactly this machine.
pub(super) fn join(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(Problem::new(
            "bad_argument",
            "gruntas takes the code at its prompt, never as an argument",
        )
        .why("That one is in your shell history now, so type a new one when asked")
        .fix_elsewhere(
            "For a new code, on your other machine",
            "gruntas machines add",
        )
        .into());
    }
    need_person(ctx, off_terminal(JOIN_OFF_TERMINAL.0, JOIN_OFF_TERMINAL.1))?;
    let mut client = super::agent::new_client(ctx)?;
    if !client.authenticated() {
        super::auth::login(ctx, &[])?;
        client = keyed_client(ctx, "gruntas")?;
    }
    join_with(ctx, client, true, None)
}

/// The first-run flow's hand-off for an account that already has machines
/// (`first_run::add_a_machine`): the same join, as the machine just signed
/// in, ending at "Joined as …". The server is not offered here — the
/// setup flow asks it after the model step.
pub(super) fn join_new_machine(ctx: &mut Ctx, client: Client) -> Result<(), Error> {
    need_person(ctx, off_terminal(JOIN_OFF_TERMINAL.0, JOIN_OFF_TERMINAL.1))?;
    join_with(ctx, client, false, None)
}

/// Where `gruntas setup` off a terminal stands on joining (D14, D16).
pub(super) enum OffTerminal {
    /// `from` is showing a code for this machine: a person reads it there.
    Showing(String),
    Joined,
}

/// `gruntas setup` with no person at the terminal, for an account that
/// already has machines. With no code, the person's machines are asked to
/// show one, and the one that does is named. With the code an agent piped
/// on stdin (`--code-stdin`, never an argument), the pairing open now is
/// joined with it, once: a wrong code is spent, and the next run asks for
/// a new one.
pub(super) fn join_off_terminal(
    ctx: &mut Ctx,
    client: Client,
    code: Option<PairingCode>,
) -> Result<OffTerminal, Error> {
    let Some(code) = code else {
        let open = match open_now(&client, None)? {
            Some(open) => open,
            None => ask_hosts(ctx, &client, None)?,
        };
        return Ok(OffTerminal::Showing(printable(&open.initiator_device.name)));
    };
    join_with(ctx, client, false, Some(code))?;
    Ok(OffTerminal::Joined)
}

/// What one pairing ended in, short of joining.
enum Spent {
    /// The code was used up (a wrong one, or one someone else tried): a new
    /// pairing, with a new code, may follow — when one of the person's
    /// machines opened it on this machine's request, as it will again. Who
    /// showed it, the pairing, and whether it was asked for.
    Code(String, String, bool),
    Failed(Error),
}

impl From<Error> for Spent {
    fn from(e: Error) -> Spent {
        Spent::Failed(e)
    }
}

/// How many codes one run takes (R-ONB-12): a wrong one is spent, and the
/// person's machine opens a new pairing with a new code.
const CODES_A_RUN: usize = 3;

fn join_with(
    ctx: &mut Ctx,
    client: Client,
    offers: bool,
    piped: Option<PairingCode>,
) -> Result<(), Error> {
    let began = jiff::Timestamp::now().as_millisecond();
    let key = client.verify_key()?;
    let who = if !key.email.is_empty() {
        &key.email
    } else if key.workspace_name.is_empty() {
        &key.workspace
    } else {
        &key.workspace_name
    };
    let _ = writeln!(ctx.io.stderr, "Signed in as {}", printable(who));
    let store = keystore(ctx)?;
    // A piped code is one try: stdin holds no second line.
    let tries = if piped.is_some() { 1 } else { CODES_A_RUN };
    let mut piped = piped;
    let mut tried = 0;
    // The pairing a spent code was for, which the registry may still list
    // a moment after it ended: never joined again.
    let mut spent = None;
    let (seq, name, device, from) = loop {
        tried += 1;
        match join_once(ctx, &client, &key, &store, piped.take(), spent.as_deref()) {
            Ok(joined) => break joined,
            Err(Spent::Code(from, pairing, true)) if tried < tries => {
                let _ = writeln!(
                    ctx.io.stderr,
                    "That code didn't work, and a code works once. Asking {from} for a new one…"
                );
                spent = Some(pairing);
            }
            Err(Spent::Code(from, ..)) => return Err(b_failed(&from)),
            Err(Spent::Failed(e)) => return Err(e),
        }
    };
    let summary = format!("Joined as '{name}'. It syncs in every workspace you're in.");
    if ctx.format == Format::Human {
        // The name alone, so the line keeps to 72 columns for any name.
        let _ = writeln!(
            ctx.io.stdout,
            "{} Joined as '{}'",
            crate::output::ui::Glyph::Ok.paint(ctx.colour),
            gruntas_client::board::sanitise(&name, 56)
        );
    }
    if !offers {
        say_ready(ctx, &name, &from, began);
        copy_accounts(ctx, &from);
        return Ok(());
    }
    let service = offer_service(ctx);
    // Said whatever the verdict (R-ALLOC-13), and before it: a join ends on
    // its one next action (D18).
    let _ = writeln!(ctx.io.stderr, "{TAKES_WORK}");
    say_ready(ctx, &name, &from, began);
    copy_accounts(ctx, &from);
    if ctx.format == Format::Human {
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "device": device.to_string(), "name": name, "seq": seq, "joined": true, "hostService": service }),
        summary,
    )
}

/// Whether this machine, joined through `from` in a run that began at
/// `began`, can take work (A15):
/// said to a person, or an agent reading for one; not with `--json`, where
/// `gruntas machines --json` says it.
#[cfg(unix)]
fn say_ready(ctx: &mut Ctx, name: &str, from: &DeviceId, began: i64) {
    if ctx.format != Format::Human {
        return;
    }
    let repositories = super::ready::offered_by(ctx, from);
    for line in super::ready::lines(&super::ready::here(ctx, repositories, began), name, None) {
        // A command keeps its place in column 4.
        let indent = line.len() - line.trim_start().len();
        let _ = writeln!(ctx.io.stdout, "{}{}", &line[..indent], printable(&line));
    }
}

#[cfg(not(unix))]
fn say_ready(_: &mut Ctx, _: &str, _: &DeviceId, _: i64) {}

/// A join ends with the offer to copy the accounts of `from`, the machine
/// that added this one (the login copy spec, D7, R-LOGIN-12).
#[cfg(unix)]
fn copy_accounts(ctx: &mut Ctx, from: &DeviceId) {
    super::copy_on_add::after_join(ctx, from);
}

#[cfg(not(unix))]
fn copy_accounts(_: &mut Ctx, _: &DeviceId) {}

/// One pairing: the keys this machine joins with (new ones if a removed
/// device left them), the pairing and its code, and the join. The last is
/// the machine that added it.
fn join_once(
    ctx: &mut Ctx,
    client: &Client,
    key: &gruntas_api::Key,
    store: &Keystore,
    piped: Option<PairingCode>,
    spent: Option<&str>,
) -> Result<(u64, String, DeviceId, DeviceId), Spent> {
    let mut device = store
        .device_key()
        .map_err(|e| fail("sync_setup_failed", e))?;
    let (mut signing, mut shared) = signer(store, &device)?;
    // Nothing here is forgotten on the registry's word: a user key left by
    // a pairing A never posted is replaced only once A's own chain says so.
    match listed(client, &device.id())? {
        Listing::Active
            if store
                .user_keys()
                .map_err(|e| fail("sync_setup_failed", e))?
                .is_some() =>
        {
            return Err(Error::from(Problem::new(
                "already_joined",
                "This machine is already one of yours, nothing to join",
            ))
            .into());
        }
        // Its keys are in the list's history, so no list takes them again:
        // the old are moved aside and it starts over with new ones.
        Listing::Removed => {
            let old = device.id();
            start_over(ctx, store)?;
            device = store
                .device_key()
                .map_err(|e| fail("sync_setup_failed", e))?;
            if device.id() == old {
                return Err(Error::from(
                    Problem::new(
                        "sync_setup_failed",
                        "This machine's old keys could not be moved aside",
                    )
                    .why("Move them aside by hand, then try again")
                    .fix("To try again", "gruntas"),
                )
                .into());
            }
            (signing, shared) = signer(store, &device)?;
        }
        _ => {}
    }
    let (open, code, asked) = match piped {
        // The code the person read off the pairing open now: with none open,
        // it is for nothing, and a new one is needed.
        Some(code) => match open_now(client, None)? {
            Some(open) => (open, code, false),
            None => {
                return Err(Error::from(
                    Problem::new("no_pairing", "That code was used, or it lapsed")
                        .why("A code works once, for 10 minutes")
                        .fix("For a new one", "gruntas setup"),
                )
                .into());
            }
        },
        None => open_pairing_and_code(ctx, client, spent)?,
    };
    let a_device = DeviceId::parse(&open.initiator_device.id)
        .ok_or_else(|| fail("malformed_response", "the pairing names no device id"))?;
    // Only the paired device's id is bound by the pairing; its name is the
    // registry's, shown as a hint.
    let from = printable(&open.initiator_device.name);
    let _ = writeln!(
        ctx.io.stderr,
        "Waiting for {}…",
        gruntas_client::board::sanitise(&from, 40)
    );
    let _ = ctx.io.stderr.flush();
    let me = NewDevice {
        kind: Kind::Device,
        device: device.public(),
        signing: signing.public(),
        name: clip(&device_name(ctx), pairing::MAX_NAME),
        os: os_name().into(),
    };
    let binding = Binding {
        kind: PeerKind::SamePersonDevice,
        user_id: key.user_id.clone(),
        a_device,
        b_device: device.id(),
        b_kind: Kind::Device,
    };
    // One client for the whole join, signed by this device for the claim;
    // B's steps still go with the key alone (`pairing_step` signs only A's).
    let mailbox = ClientMailbox {
        client: Client::new(&client.base_url, &client.token).signed_by(shared),
        id: open.id.clone(),
    };
    let waited = super::journey::waiting();
    let keep = keep_carried(ctx);
    let joined = pairing_join::join(
        &mailbox,
        store,
        &device,
        binding,
        code,
        me,
        &pairing_join::Timing::default(),
        &*keep,
    );
    drop(waited);
    match joined {
        Ok(pairing_join::Joined { seq, name }) => Ok((seq, name, device.id(), a_device)),
        Err(JoinFailed::CodeUsedUp) => Err(Spent::Code(from, open.id, asked)),
        // This machine's own disk said no, not the code: said as it is,
        // and no new code asked for, which would fail the same way.
        Err(JoinFailed::Locks(why)) => Err(Error::from(
            Problem::new("pairing_failed", "This machine could not keep the lock records its pairing carried, so nothing was kept")
                .why(gruntas_client::board::sanitise(&why, 400))
                .fix("Then, for a new code", "gruntas"),
        )
        .into()),
        Err(JoinFailed::NotAdded) => Err(Error::from(
            Problem::new("pairing_failed", format!("'{}' did not add this machine, nothing was kept", gruntas_client::board::sanitise(&from, 20)))
                .why("Or it could not be seen to. A code works once")
                .fix("For a new code", "gruntas"),
        )
        .into()),
    }
}

/// The lines that tell the person where the code is (R-ONB-12): the
/// screen's one next action, to type it at the prompt under them.
pub(super) fn showing(colour: bool, from: &str) -> Vec<String> {
    let mut lines = vec![format!(
        "'{}' is showing a code for this machine",
        gruntas_client::board::sanitise(from, 24)
    )];
    lines.extend(crate::output::ui::hint_lines(
        colour,
        "Type it below. It is in its notification, or run there",
        "gruntas machines",
    ));
    lines
}

/// No machine of the person's to show a code (R-ONB-15): what to do, and
/// way A from a machine that can reach this one.
fn no_host() -> Error {
    let host = super::machine::host_name();
    fail(
        "no_host_online",
        format!(
            "None of your machines is online to show a code. Wake one, or run gruntas on it. Then: gruntas setup. Or, on a machine that can reach this one: gruntas machines add {host}"
        ),
    )
}

/// The pairing open for this machine to join now, if any. The registry
/// shows a party its own latest pairing, ended or not (`pairing_gone`), and
/// anyone else the one still waiting for a joiner (`no_pairing` when
/// none): one already joined, ended, or `spent` by this run is none, so a
/// later run is never stuck on a pairing a wrong code ended.
fn open_now(client: &Client, spent: Option<&str>) -> Result<Option<Pairing>, Error> {
    match client.find_open_pairing() {
        Ok(open)
            if open.state == "open"
                && Field::JoinerMessage.blob(&open).is_none()
                && Some(open.id.as_str()) != spent =>
        {
            Ok(Some(open))
        }
        Ok(_) => Ok(None),
        Err(e) if matches!(e.code().as_str(), "no_pairing" | "pairing_gone") => Ok(None),
        Err(e) => Err(e),
    }
}

/// A pairing a person already has open (a `gruntas machines add` or `gruntas
/// devices add` on another machine) is joined as it stands. With none, the
/// new machine asks the person's hosts for one and waits for it, then asks
/// for the code the host shows. Whether the hosts were asked.
fn open_pairing_and_code(
    ctx: &mut Ctx,
    client: &Client,
    spent: Option<&str>,
) -> Result<(Pairing, PairingCode, bool), Error> {
    // Asked to show its own (`--show-code`): the person types it on one of
    // theirs (D13's fallback).
    if ctx.f.show_code {
        return own_code(ctx, client, spent);
    }
    let (open, asked) = match open_now(client, spent)? {
        Some(open) => (open, false),
        None => (ask_hosts(ctx, client, spent)?, true),
    };
    let _ = writeln!(
        ctx.io.stderr,
        "{}",
        showing(ctx.colour, &printable(&open.initiator_device.name)).join("\n")
    );
    let code = typed_code(ctx)?;
    Ok((open, code, asked))
}

/// `--show-code`: this machine draws its own code, shows it with the
/// command that types it on one of the person's (`gruntas machines add
/// <code>`, D13, D21), and waits the code's ten minutes for the pairing
/// that command opens. A pairing open before it was shown is another
/// machine's code, never joined with this one. The code is joined once,
/// as a typed one is.
fn own_code(
    ctx: &mut Ctx,
    client: &Client,
    spent: Option<&str>,
) -> Result<(Pairing, PairingCode, bool), Error> {
    use crate::output::ui::{facts, hint_lines};
    let before = open_now(client, spent)?.map(|p| p.id);
    let code = PairingCode::generate();
    let c = ctx.colour;
    let mut lines = vec![format!("Code: {code}")];
    lines.extend(hint_lines(
        c,
        "On one of your machines, run",
        &format!("gruntas machines add {code}"),
    ));
    lines.push(format!(
        "  {}",
        facts(
            c,
            &[
                "Waiting for it",
                "once, within 10 minutes",
                "Ctrl-C to stop"
            ]
        )
    ));
    let _ = writeln!(ctx.io.stderr, "{}", lines.join("\n"));
    let _ = ctx.io.stderr.flush();
    let _waited = super::journey::waiting();
    let poll = if unattended(ctx) {
        Duration::from_millis(100)
    } else {
        POLL
    };
    let deadline = Instant::now() + WAIT;
    loop {
        match open_now(client, spent) {
            Ok(Some(open)) if Some(&open.id) != before.as_ref() => return Ok((open, code, false)),
            Ok(_) => {}
            Err(e) if e.status == 0 => {}
            Err(e) => return Err(e),
        }
        if Instant::now() > deadline {
            return Err(Problem::new(
                "pairing_expired",
                "No machine typed the code in 10 minutes, nothing was kept",
            )
            .fix("For a new one", "gruntas")
            .into());
        }
        std::thread::sleep(poll);
    }
}

/// How long the new machine waits for a host to open a pairing before it
/// says none is online: three of a host's refreshes (`announce::EVERY`) and a
/// breath. A debug build's tests shorten it.
fn no_host_after(ctx: &Ctx) -> Duration {
    let tested = ctx
        .env("GRUNTAS_TEST_NO_HOST_SECS")
        .parse::<u64>()
        .ok()
        .filter(|_| cfg!(debug_assertions));
    Duration::from_secs(tested.unwrap_or(40))
}

/// The new machine asks the person's hosts, and waits for the pairing one
/// of them opens.
fn ask_hosts(ctx: &mut Ctx, client: &Client, spent: Option<&str>) -> Result<Pairing, Error> {
    let name = clip(&device_name(ctx), pairing::MAX_NAME);
    let (request, fresh) = match client.request_pairing(&name, os_name()) {
        Ok(r) => (r, true),
        // One already recorded (the answer to an earlier try was lost, or
        // this very machine asked a moment ago): read it.
        Err(e) if e.code() == "pairing_request_pending" => (client.pairing_request()?, false),
        Err(e) if e.code() == "no_device_list" => {
            return Err(Problem::new(
                "no_device_list",
                "Your account has no machines yet to show a code",
            )
            .fix("To set this one up first", "gruntas setup")
            .into());
        }
        Err(e) => return Err(e),
    };
    // The registry saw none of the person's machines in its presence window:
    // nothing will show a code, so this is said now, not after the wait.
    if request.machines_online == Some(false) {
        return Err(no_host());
    }
    // Answered as it was made (only a request made just now says so; one
    // read back may be an old answer): a pairing is live for the person, so no host
    // is asked to open another. One this machine can join is joined; one
    // already joined (an earlier run stopped mid-join, or another machine)
    // is waited out, said now rather than as no machine online.
    if fresh && request.state == PairingRequestState::PairingOpen {
        return match open_now(client, spent)? {
            Some(open) => Ok(open),
            None => Err(Problem::new(
                "pairing_busy",
                "A join for your account is already under way",
            )
            .why("It ends within 10 minutes")
            .fix("Then", "gruntas setup")
            .into()),
        };
    }
    let _ = writeln!(ctx.io.stderr, "Asking your other machines to show a code…");
    let _ = ctx.io.stderr.flush();
    let poll = if unattended(ctx) {
        Duration::from_millis(100)
    } else {
        Duration::from_secs(request.poll_interval.clamp(1, 5))
    };
    // A host online refreshes its presence every few seconds, and a request
    // reaches it in that refresh: a few refreshes with no pairing opened
    // means none is. (The new machine is no device yet, so it cannot read
    // which are online.)
    let _waited = super::journey::waiting();
    let deadline = Instant::now() + no_host_after(ctx);
    loop {
        // The state is a hint that stays after its pairing ends: the pairing
        // itself says whether there is one to join.
        match open_now(client, spent) {
            Ok(Some(open)) => return Ok(open),
            Ok(None) => {}
            Err(e) if e.status == 0 => {}
            Err(e) => return Err(e),
        }
        if client
            .pairing_request()
            .is_ok_and(|r| r.state == PairingRequestState::Expired)
            || Instant::now() > deadline
        {
            return Err(no_host());
        }
        std::thread::sleep(poll);
    }
}

/// The offer to start over as a new machine, for a machine whose keys were
/// removed from the list: yes moves the old device and signing keys aside
/// (each renamed beside itself, never deleted), and new ones are made. Off
/// a terminal (`gruntas setup` run by an agent) nobody is asked: it starts
/// over, and says so (R-ONB-12).
fn start_over(ctx: &mut Ctx, store: &Keystore) -> Result<(), Error> {
    let question = "This machine was removed. Start it over as a new machine?";
    if !(ctx.io.stdin_tty && ctx.io.err_tty) && !unattended(ctx) {
        let _ = writeln!(
            ctx.io.stderr,
            "This machine was removed, so it starts over as a new machine."
        );
    } else if unattended(ctx) {
        super::journey::record(super::journey::Event::Question(question));
        let _ = writeln!(
            ctx.io.stderr,
            "{} {question} [Y/n] yes",
            Glyph::Ask.paint(ctx.colour)
        );
    } else if !super::input::confirm(
        ctx,
        &Question::yes_no("start_over", question)
            .default("y")
            .person_only(),
        None,
    )? {
        return Err(
            Problem::new("selection_cancelled", "This machine stays as it was")
                .why("It can join only with new keys")
                .into(),
        );
    }
    let stamp = now();
    for slot in [Slot::Device, Slot::Signing] {
        let from = std::path::PathBuf::from(store.describe(slot));
        let mut to = from.clone().into_os_string();
        to.push(format!(".removed-{stamp}"));
        match std::fs::rename(&from, std::path::PathBuf::from(&to)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(fail(
                    "sync_setup_failed",
                    format!("{} could not be moved aside: {e}", from.display()),
                ));
            }
        }
    }
    let _ = writeln!(
        ctx.io.stderr,
        "The old keys are moved aside (…removed-{stamp})."
    );
    Ok(())
}

/// What a join ends saying (R-ALLOC-13): acceptance is the default.
const TAKES_WORK: &str = "  It takes work from your other machines in trusted repositories.\n  To turn that off:\n    gruntas server accept off";

/// The server a machine needs to take work, offered at the end of a join,
/// yes by default: a laptop joined only to follow declines, and that no
/// is recorded as `gruntas server uninstall` records it (R-SRV-11). The
/// join is done whatever happens here, so a server that will not start is
/// said, never an error. Whether it was installed.
#[cfg(unix)]
fn offer_service(ctx: &mut Ctx) -> bool {
    use gruntas_harness::daemon::service;
    // Asked once: a person who declined it keeps their answer, and a server
    // already installed has nothing to ask.
    if super::server::declined() {
        return false;
    }
    if service::path(service::Platform::here(), ctx.io.env).is_ok_and(|p| p.is_file()) {
        return true;
    }
    let question = "Start the server here, so it takes work while you're away?";
    // `None` is no answer: stdin closed, Esc or Ctrl-C.
    let answer = if unattended(ctx) {
        // No line at all (stdin closed) is no answer: a test stand-in never
        // installs a service it was not asked to.
        let line = super::input::piped(64, false).unwrap_or_default();
        let answer =
            (!line.is_empty()).then(|| !matches!(line.trim().to_lowercase().as_str(), "n" | "no"));
        let _ = writeln!(
            ctx.io.stderr,
            "{} {question} [Y/n] {}",
            Glyph::Ask.paint(ctx.colour),
            if answer == Some(true) { "yes" } else { "no" }
        );
        answer
    } else {
        super::input::confirm(
            ctx,
            &Question::yes_no("server", question).default("y"),
            None,
        )
        .ok()
    };
    if answer != Some(true) {
        // Only a real no is kept as declined, as first run keeps it.
        if answer == Some(false)
            && let Err(e) = super::server::decline(true)
        {
            let _ = writeln!(ctx.io.stderr, "Your answer was not kept: {}", e.fix());
        }
        // To a person, how to start it later is the readiness lines' next
        // action; they are not said with --json.
        let later = if ctx.format == Format::Human {
            ""
        } else {
            ". To start it later:\n    gruntas server install"
        };
        let _ = writeln!(ctx.io.stderr, "  Not started{later}");
        return false;
    }
    match super::host::set_service(ctx, true) {
        Ok((file, _)) => {
            let _ = writeln!(
                ctx.io.stderr,
                "The server starts on its own: {}",
                file.display()
            );
            true
        }
        Err(e) => {
            let _ = writeln!(
                ctx.io.stderr,
                "{} The server did not start: {}\n  To try again:\n    gruntas server install",
                Glyph::Warn.paint(ctx.colour),
                e.fix()
            );
            false
        }
    }
}

#[cfg(not(unix))]
fn offer_service(_: &mut Ctx) -> bool {
    false
}

#[derive(PartialEq, Eq)]
enum Listing {
    Never,
    Active,
    Removed,
}

/// Where `device` stands on the person's device list as the registry serves
/// it, replaying its adds and removes: only ever a reason to refuse, so the
/// registry's word is enough, and it never makes this machine forget.
fn listed(client: &Client, device: &DeviceId) -> Result<Listing, Error> {
    let list = client.device_list_all()?;
    let mut at = Listing::Never;
    for e in entries(&list)?
        .iter()
        .filter_map(|e| Entry::decode(&e.bytes).ok())
    {
        if e.subjects.iter().any(|s| s.id() == *device) {
            at = match e.action {
                Action::Add => Listing::Active,
                Action::Remove => Listing::Removed,
                _ => at,
            };
        }
    }
    Ok(at)
}

/// The registry's mailbox as `gruntas sync join` reaches it: `client` is
/// the keyed client, signed by this device, and `id` the pairing it is in.
struct ClientMailbox {
    client: Client,
    id: String,
}

impl Mailbox for ClientMailbox {
    fn step(&self, step: PairingStep, message: &[u8]) -> Result<(), Error> {
        self.client.pairing_step(step, message).map(|_| ())
    }

    fn read(&self) -> Result<Pairing, Error> {
        self.client.show_pairing(&self.id)
    }

    fn end(&self) {
        let _ = self.client.end_pairing();
    }

    fn claim_device(&self) -> Result<(), Error> {
        self.client.claim_key_device().map(|_| ())
    }

    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::e2e::DeviceKey;

    /// BC02: before a browser is added, the person is told which devices
    /// must run this release — every other one, by name, not this machine
    /// and not the recovery kit.
    #[test]
    fn bc02_the_browser_warning_names_every_other_device() {
        let subject = |kind: Kind, name: &str| {
            (
                Subject {
                    kind,
                    name: name.into(),
                    os: "linux".into(),
                    device: DeviceKey::generate().public(),
                    signing: SigningKey::generate().public(),
                },
                SigningKey::generate(),
            )
        };
        let (mut laptop, lk) = subject(Kind::Device, "laptop");
        laptop.signing = lk.public();
        let (kit, kk) = subject(Kind::Recovery, "recovery kit");
        let kit = Subject {
            signing: kk.public(),
            ..kit
        };
        let (chain, start) = Chain::start(laptop.clone(), &lk, Some((kit, &kk)), 1_000).unwrap();
        let (desk, tablet) = (
            subject(Kind::Device, "desk").0,
            subject(Kind::Device, "tablet").0,
        );
        let (chain, _) = chain
            .batch(
                &start.newest,
                vec![Change::Add(desk), Change::Add(tablet)],
                laptop.id(),
                &lk,
                1_001,
            )
            .unwrap();
        let said = browser_warning(false, &chain, laptop.id(), false).join("\n");
        assert!(
            said.contains("'desk', 'tablet'")
                && said.contains("this release or later")
                && said.contains("stop syncing"),
            "{said}"
        );
        assert!(
            !said.contains("laptop") && !said.contains("recovery"),
            "{said}"
        );
        assert!(said.lines().all(|l| l.chars().count() <= 72), "{said}");
        // Alone on the list, nothing needs upgrading.
        let (alone, _) = Chain::start(laptop.clone(), &lk, None, 1_000).unwrap();
        assert!(
            !browser_warning(false, &alone, laptop.id(), false)
                .join("\n")
                .contains("must run")
        );
    }

    /// B11 (advisor M1): the yes is the only witness of a pairing's pin, so
    /// a browser carrying an approval key is said to approve new machines,
    /// with other devices on the list or alone; none is said never to add
    /// one.
    #[test]
    fn b11_the_browser_question_says_it_can_approve_new_machines() {
        let laptop_key = SigningKey::generate();
        let laptop = Subject {
            kind: Kind::Device,
            name: "laptop".into(),
            os: "linux".into(),
            device: DeviceKey::generate().public(),
            signing: laptop_key.public(),
        };
        let (alone, start) = Chain::start(laptop.clone(), &laptop_key, None, 1_000).unwrap();
        let desk = Subject {
            kind: Kind::Device,
            name: "desk".into(),
            os: "linux".into(),
            device: DeviceKey::generate().public(),
            signing: SigningKey::generate().public(),
        };
        let (two, _) = alone
            .batch(
                &start.newest,
                vec![Change::Add(desk)],
                laptop.id(),
                &laptop_key,
                1_001,
            )
            .unwrap();
        for chain in [&alone, &two] {
            let with = browser_warning(false, chain, laptop.id(), true).join("\n");
            assert!(
                with.contains("approve new machines you add by a link"),
                "{with}"
            );
            let without = browser_warning(false, chain, laptop.id(), false).join("\n");
            assert!(!without.contains("approve"), "{without}");
            for said in [&with, &without] {
                assert!(!said.contains("never adds"), "{said}");
                assert!(said.lines().all(|l| l.chars().count() <= 72), "{said}");
            }
        }
        assert!(
            browser_warning(false, &two, laptop.id(), true)
                .join("\n")
                .contains("'desk'")
        );
    }

    /// B06: a client that can't be made an approver here is said in the
    /// CLI language: `!`, its name, why, and one next action.
    #[test]
    fn b06_a_client_that_cant_approve_is_said_with_one_way_on() {
        let said = approver_unkept(false, "Chrome on Linux");
        assert_eq!(
            said,
            [
                "! 'Chrome on Linux' can't approve new machines yet",
                "  This machine couldn't save its approval key.",
                "→ To add it again, remove it first:",
                "    gruntas machines remove 'Chrome on Linux'"
            ]
        );
        assert!(
            approver_unkept(true, "x").concat().contains("\x1b["),
            "the glyph is painted"
        );
        // The longest name a client has (64 bytes): every line but the command, alone on its own, within 72 columns.
        let long = approver_unkept(
            false,
            &"Chrome on a computer with a very long name, longer than most do "
                .chars()
                .take(64)
                .collect::<String>(),
        );
        assert!(
            long.iter()
                .filter(|l| !l.starts_with("    gruntas"))
                .all(|l| l.chars().count() <= 72)
                && long.iter().filter(|l| l.starts_with('→')).count() == 1,
            "{long:?}"
        );
        assert!(
            !said.concat().to_lowercase().contains("browser") && !said.concat().contains("pairing"),
            "the CLI's words"
        );
    }

    /// A peer's name in a command is one shell word, whatever it holds.
    #[test]
    fn b13_a_name_in_a_command_is_one_shell_word() {
        use gruntas_client::shell::quoted as shell_quoted;
        assert_eq!(shell_quoted("studio"), "'studio'");
        assert_eq!(shell_quoted("x'; id; '"), r"'x'\''; id; '\'");
        assert_eq!(shell_quoted("$(id)"), "'$(id)'");
    }

    /// A name that starts with `-` is put after `--`, and the parser reads
    /// it there as the name, not a flag.
    #[test]
    fn b13_a_name_starting_with_a_dash_is_removed_after_dashes() {
        assert_eq!(remove_command("studio"), "gruntas machines remove 'studio'");
        assert_eq!(remove_command("-rf"), "gruntas machines remove -- '-rf'");
        let words: Vec<String> = ["machines", "remove", "--", "--json"]
            .map(String::from)
            .to_vec();
        let (f, positionals, parsed) = crate::cli::flags::parse(&words);
        assert!(parsed.is_ok() && !f.json, "{parsed:?}");
        assert_eq!(positionals, ["machines", "remove", "--json"]);
        let (_, _, without) = crate::cli::flags::parse(
            &words[..2]
                .iter()
                .cloned()
                .chain(["-rf".to_string()])
                .collect::<Vec<_>>(),
        );
        assert!(
            without.is_err(),
            "without --, a leading dash is read as a flag"
        );
    }

    /// B11 (B08 security r3): a first machine's browser pairing is refused
    /// on a list with another device on it, before any pairing is opened:
    /// the browsers of a list not started here are added at a terminal.
    #[test]
    fn b11_first_browser_refuses_a_list_with_another_device_and_opens_nothing() {
        use gruntas_client::recovery::RecoveryKit;
        const TOKEN: &str = "krowk_sk_firstbrowser#laptop";
        let registry = gruntas_devregistry::start(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let api = format!("{}/v1", registry.url());
        let home =
            std::env::temp_dir().join(format!("gruntas-b11-first-browser-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let store = Keystore::new(&home);
        let (device, signing) = (store.device_key().unwrap(), store.signing_key().unwrap());
        let kit = RecoveryKit::generate().device();
        let me = Subject {
            kind: Kind::Device,
            name: "laptop".into(),
            os: "Linux".into(),
            device: device.public(),
            signing: signing.public(),
        };
        let recovery = Subject {
            kind: Kind::Recovery,
            name: "recovery kit".into(),
            os: String::new(),
            device: kit.key.public(),
            signing: kit.signing.public(),
        };
        let (chain, start) =
            Chain::start(me, &signing, Some((recovery, &kit.signing)), 1_000).unwrap();
        let desk = Subject {
            kind: Kind::Device,
            name: "desk".into(),
            os: "Linux".into(),
            device: DeviceKey::generate().public(),
            signing: SigningKey::generate().public(),
        };
        let (_, two) = chain
            .batch(
                &start.newest,
                vec![Change::Add(desk)],
                device.id(),
                &signing,
                1_001,
            )
            .unwrap();
        let post = |b: &gruntas_client::device_chain::Batch| ListPost {
            entries: b
                .entries
                .iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect(),
            links: b.links.iter().map(|l| hex(l)).collect(),
            wraps: b
                .wraps
                .iter()
                .map(|(d, w)| (d.to_string(), hex(w)))
                .collect(),
            start_over: false,
        };
        let client = Client::new(&api, TOKEN)
            .signed_by(DeviceSigner::new(device.id(), store.signing_key().unwrap()).shared());
        client.init_device_list(&post(&start)).unwrap();
        client.append_device_list(&post(&two)).unwrap();
        store
            .save_user_keys(&UserKeys::new(start.newest.clone(), []).unwrap())
            .unwrap();
        store.save_device_list(&start.entries).unwrap();

        let (home_s, api_s) = (home.to_string_lossy().to_string(), api.clone());
        let env = move |k: &str| match k {
            "GRUNTAS_HOME" => home_s.clone(),
            "GRUNTAS_API_URL" => api_s.clone(),
            _ => String::new(),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut io = super::super::Io {
            stdout: &mut out,
            stderr: &mut err,
            env: &env,
            tty: false,
            err_tty: false,
            stdin_tty: false,
        };
        let mut ctx = Ctx {
            io: &mut io,
            f: super::super::flags::Flags::default(),
            format: Format::Human,
            colour: false,
            filter: None,
        };
        let code = PairingCode::generate().to_string();
        let refused = first_browser(
            &mut ctx,
            TOKEN,
            &code,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            format!("{refused:?}").contains("not the only one"),
            "{refused:?}"
        );
        // The registry has no pairing to show: none was opened, and it was asked.
        let open = Client::new(&api, TOKEN).find_open_pairing();
        assert!(
            open.as_ref().is_err_and(|e| e.code() == "no_pairing"),
            "no pairing was opened: {open:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
