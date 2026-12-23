//! Every machine that joins is announced (onboarding R-ONB-32, D17 (4)).
//!
//! **Writing** (`announce`): the machine that signs a new machine's add
//! entry — `gruntas machines add <host>` (way A) or the host that answered
//! its code (way B) — writes a `machine_added` record to the central store
//! beside it, sealed and signed (`gruntas_client::store::joined`): how it was
//! added, and by whom. Written once; a re-run finding it written is done.
//!
//! **Reading** (`Watcher::look`): each of the person's machines running the
//! server looks at its verified device list with each presence refresh. Only
//! while a machine is new does it call the registry: the store's feed, read
//! on from where it last stopped. A
//! machine on it that this one has not seen before is announced on the
//! desktop, once: `<name> joined (<how>). Not you? gruntas machines remove
//! <name>.` The how comes from its announcement, opened and held to the
//! verified list; one that is missing or does not check, after `GRACE` (the
//! adding machine writes it just after the entry; four times that when the
//! store could not be read through), reads `how unknown`. The
//! line stays for `gruntas status` until it is seen there (`unseen`,
//! `seen`). The first look on a machine takes the list as it is, so a
//! machine announces only what joins after it started looking.
//!
//! A machine added by a link approved in a browser (the onboarding-link
//! spec, D10, as the CLI language's D12 words it) is toasted instead as
//! `! <name> joined · approved in <client> on <machine>`, the browser and
//! the adding machine as the verified list names them, then `→ Not you?
//! Remove it:` and the command alone on its line (`link_toast`).

use super::records::Registry;
use gruntas_api::Client;
use gruntas_api::state::{Kind as Wire, Put, WRITTEN};
use gruntas_client::assistant::{Fetched, RecordKind, RecordStore};
use gruntas_client::device_chain::{Chain, Device, Kind};
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::store::joined::{
    By, How, MachineAdded, open_machine_added_by, seal_machine_added,
};
use gruntas_client::store::{IdKey, Kind as StoreKind, Reader, RecordId, Stored, Writer, id_key};
use gruntas_client::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The file under gruntas's home what was announced is kept in.
pub const FILE: &str = "machines-joined.json";
/// Held while the file is read and written again.
const LOCK: &str = "machines-joined.lock";
/// How long a new machine's announcement is waited for before the line
/// says `how unknown`.
pub const GRACE: Duration = Duration::from_secs(120);
/// The most lines kept unseen.
const UNSEEN: usize = 32;

/// `added` (the new device and its add entry's seq), announced by the
/// writer as added `how`, `by`. A record already written is done.
#[allow(clippy::too_many_arguments)]
pub fn announce(
    api: &Client,
    keys: &UserKeys,
    chain: &Chain,
    device: DeviceId,
    signing: &SigningKey,
    added: (DeviceId, u64),
    how: How,
    by: By,
) -> Result<(), String> {
    let person = api.user_id().map_err(|e| super::announce::words(&e))?;
    let writer = Writer {
        device,
        signing,
        keys,
        current_generation: chain.generation(),
    };
    let reader = Reader { keys, chain };
    let (ids, _) =
        id_key::establish(&Registry(api), &person, &writer, &reader).map_err(|e| e.to_string())?;
    let body = MachineAdded {
        device: added.0.to_string(),
        added: added.1,
        how,
        by,
    };
    let (id, sealed) = seal_machine_added(&body, &ids, &writer).map_err(|e| e.to_string())?;
    let put = Put {
        id: &id.to_string(),
        kind: Wire::MachineAdded,
        version: 1,
        replaces: 0,
        hint: gruntas_api::state::Hint::None,
        sealed: &sealed.bytes,
    };
    match api.put_state_record(&put) {
        Ok(_) => Ok(()),
        Err(e) if e.code() == WRITTEN => Ok(()),
        Err(e) => Err(super::announce::words(&e)),
    }
}

/// The line for `name`, as its announcement says it was added.
pub fn line(name: &str, added: Option<&MachineAdded>) -> String {
    // A notifier must never read the line as an option.
    let name = if name.starts_with('-') {
        format!("'{name}'")
    } else {
        name.to_string()
    };
    let how = match added {
        None => "how unknown".to_string(),
        Some(a) => match &a.by {
            By::Agent { harness, session } => format!(
                "{}, by {} in session {}",
                a.how.word(),
                harness_shown(harness),
                session_shown(session)
            ),
            By::Person | By::Unknown | By::Browser { .. } => a.how.word().to_string(),
        },
    };
    format!("{name} joined ({how}). Not you? gruntas machines remove {name}")
}

/// The widest a toast's line is (the CLI language's D1).
const WIDTH: usize = 72;

/// What line 1 and the command line hold beside the names.
const LINE_ONE: &str = "! ";
const JOINED: &str = " joined · approved in ";
const ON: &str = " on ";
const REMOVE: &str = "    gruntas machines remove ";

/// The toast for `name`, added by a link approved in the browser `client`
/// by the machine `machine` (D10, CLI language D12): the answer, then the
/// one next action with its command alone on an indented line. Every name
/// is one word on line 1 (`shown`), quoted unless plain, so none reads as
/// the toast's own words; and the line keeps to `WIDTH` columns, the
/// longest name cut first. The command names `name` whole, or, when it
/// would not fit `WIDTH`, the list the person removes it from.
pub fn link_toast(name: &str, client: &str, machine: &str) -> String {
    let mut cut = [
        name.chars().count(),
        client.chars().count(),
        machine.chars().count(),
    ];
    let names = [name, client, machine];
    let line = |cut: &[usize; 3]| {
        let w: Vec<String> = names.iter().zip(cut).map(|(n, c)| shown(n, *c)).collect();
        format!("{LINE_ONE}{}{JOINED}{}{ON}{}", w[0], w[1], w[2])
    };
    while gruntas_client::board::width(&line(&cut)) > WIDTH {
        let widest = (0..3)
            .max_by_key(|i| {
                (
                    gruntas_client::board::width(&shown(names[*i], cut[*i])),
                    usize::MAX - i,
                )
            })
            .unwrap_or(0);
        if cut[widest] <= 1 {
            break;
        }
        cut[widest] -= 1;
    }
    let command = format!("{REMOVE}{}", shell_word(name));
    let action = if gruntas_client::board::width(&command) <= WIDTH {
        format!("→ Not you? Remove it:\n{command}")
    } else {
        "→ Not you? Remove it from your machines:\n    gruntas machines".to_string()
    };
    format!("{}\n{action}", line(&cut))
}

/// `name` as one word on a toast's line 1, its first `chars` characters
/// with `…` when cut: as it is when plain, else quoted (`shell_word`).
fn shown(name: &str, chars: usize) -> String {
    let all = name.chars().count();
    let kept: String = name.chars().take(chars.min(all)).collect();
    if chars < all {
        shell_word(&format!("{kept}…"))
    } else {
        shell_word(&kept)
    }
}

/// A name as one shell word: as it is when every character is plain, else
/// single-quoted with its own quotes escaped, so a name the new machine
/// chose never runs as a command when the line is pasted. The command
/// line's rule (`machines_view::shell_word`), which this crate cannot reach.
fn shell_word(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@+=-".contains(c))
        && !name.starts_with('-')
    {
        return name.to_string();
    }
    format!("'{}'", name.replace('\'', "'\\''"))
}

/// The line for the device `d`, as its announcement, signed by `signer`,
/// says it was added: a link's toast when it names the browser that
/// approved it, on the list. The remove command names `d` as the list
/// does, untrimmed, so it reaches this machine and no other.
fn line_for(d: &Device, added: Option<&(MachineAdded, DeviceId)>, chain: &Chain) -> String {
    let name = if d.name.chars().any(char::is_control) {
        super::introduce::printable(&d.name)
    } else {
        d.name.clone()
    };
    if let Some((a, signer)) = added
        && let (How::Link, By::Browser { device }) = (a.how, &a.by)
    {
        // The client named must be a browser, and the machine a machine: a
        // listed machine cannot word a toast that blames another kind.
        let named = |id: &str, kind: Kind| {
            chain
                .devices()
                .iter()
                .find(|x| x.id().to_string() == *id && x.kind == kind)
                .map(|x| super::introduce::printable(&x.name))
        };
        if let (Some(client), Some(machine)) = (
            named(device, Kind::Browser),
            named(&signer.to_string(), Kind::Device),
        ) {
            return link_toast(&name, &client, &machine);
        }
    }
    line(&super::introduce::printable(&d.name), added.map(|(a, _)| a))
}

fn harness_shown(h: &str) -> &'static str {
    match h {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "pi" => "pi",
        _ => "an agent",
    }
}

/// A session id as signed by one of the person's machines: shown short,
/// and only in characters a session id has.
fn session_shown(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(36)
        .collect();
    if s.is_empty() { "unknown".into() } else { s }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// The devices already announced, or there at the first look, hex.
    known: Vec<String>,
    /// The lines `gruntas status` has yet to show.
    unseen: Vec<String>,
}

fn read(home: &std::path::Path) -> Option<Kept> {
    let bytes = std::fs::read(home.join(FILE)).ok()?;
    let kept = serde_json::from_slice(&bytes).ok();
    if kept.is_none() {
        eprintln!("gruntas: {FILE} did not read; the machines on your list now are taken as seen");
    }
    kept
}

/// The file read again, changed by `change` and written: the daemon and
/// `gruntas status` each change only their own part of what is there now.
fn update(home: &std::path::Path, change: impl FnOnce(&mut Kept)) {
    // Held from the read to the write, so neither loses the other's change.
    let _held = crate::usage::lock(&home.join(LOCK))
        .map_err(|e| eprintln!("gruntas: the machines that joined are kept unlocked: {e}"));
    let mut kept = read(home).unwrap_or_default();
    change(&mut kept);
    let over = kept.unseen.len().saturating_sub(UNSEEN);
    kept.unseen.drain(..over);
    let bytes = serde_json::to_vec(&kept).expect("the announced machines encode");
    if let Err(e) = crate::daemon::registry::write_private_synced(home, FILE, &bytes) {
        eprintln!("gruntas: the machines that joined could not be kept: {e}");
    }
}

/// The lines `gruntas status` has yet to show.
pub fn unseen(home: &std::path::Path) -> Vec<String> {
    read(home).map(|k| k.unseen).unwrap_or_default()
}

/// The lines `shown` were seen: no longer shown. A line the daemon added
/// meanwhile stays.
pub fn seen(home: &std::path::Path, shown: &[String]) {
    if !shown.is_empty() {
        update(home, |k| k.unseen.retain(|l| !shown.contains(l)));
    }
}

/// Shows a line.
pub type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// A machine's look-out for machines joining its list.
pub struct Watcher {
    home: Option<PathBuf>,
    notify: Notify,
    grace: Duration,
    /// The devices known; none before the first look.
    known: Option<HashSet<String>>,
    /// New machines whose announcement is still awaited, since when.
    waiting: HashMap<String, Instant>,
    /// The store's id key, its machine_added records read so far by id,
    /// and the feed's cursor past them: each look reads only what is new.
    ids: Option<IdKey>,
    records: HashMap<String, gruntas_api::state::Stored>,
    since: u64,
}

impl Watcher {
    /// Keeping what it announced under `home` (none: in memory only).
    pub fn new(home: Option<PathBuf>, notify: Notify) -> Watcher {
        Watcher {
            home,
            notify,
            grace: GRACE,
            known: None,
            waiting: HashMap::new(),
            ids: None,
            records: HashMap::new(),
            since: 0,
        }
    }

    /// With `grace` in place of `GRACE` (a test's).
    pub fn with_grace(mut self, grace: Duration) -> Watcher {
        self.grace = grace;
        self
    }

    /// One look at `chain`, verified and current, as `me` reads it with
    /// `api` and `keys`. Calls the registry only while a machine is new.
    pub fn look(&mut self, api: &Client, keys: &UserKeys, chain: &Chain, me: DeviceId) {
        let known = match self.known.take().or_else(|| {
            self.home
                .as_deref()
                .and_then(read)
                .map(|k| k.known.into_iter().collect())
        }) {
            Some(k) => k,
            // The first look: the list as it is is known.
            None => {
                let all: HashSet<String> =
                    chain.devices().iter().map(|d| d.id().to_string()).collect();
                if let Some(home) = &self.home {
                    update(home, |k| k.known.extend(all.iter().cloned()));
                }
                self.known = Some(all);
                return;
            }
        };
        let mut known = known;
        let new: Vec<&Device> = chain
            .devices()
            .iter()
            .filter(|d| {
                d.kind == Kind::Device && d.id() != me && !known.contains(&d.id().to_string())
            })
            .collect();
        self.waiting
            .retain(|id, _| new.iter().any(|d| d.id().to_string() == *id));
        let mut lines = Vec::new();
        if !new.is_empty() {
            let reader = Reader { keys, chain };
            // Read through to the feed's end: a missing record is missing.
            // A read that failed waits longer before saying so.
            let complete = self.read_store(api, &reader);
            let wait = if complete { self.grace } else { self.grace * 4 };
            for d in new {
                let id = d.id().to_string();
                let since = *self.waiting.entry(id.clone()).or_insert_with(Instant::now);
                let added = self.ids.as_ref().and_then(|ids| {
                    let r = self.records.get(&ids.machine_added(&d.id()).to_string())?;
                    let stored = Stored {
                        id: RecordId::parse(&r.id)?,
                        kind: StoreKind::MachineAdded,
                        version: r.version,
                        sealed: r.sealed.clone(),
                    };
                    open_machine_added_by(&stored, ids, &reader, d).ok()
                });
                if added.is_none() && since.elapsed() < wait {
                    continue;
                }
                let line = line_for(d, added.as_ref(), chain);
                (self.notify)(&line);
                self.waiting.remove(&id);
                known.insert(id);
                lines.push(line);
            }
        }
        if !lines.is_empty()
            && let Some(home) = &self.home
        {
            update(home, |k| {
                k.known.extend(
                    known
                        .iter()
                        .filter(|id| !k.known.contains(id))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                k.unseen.extend(lines);
            });
        }
        self.known = Some(known);
    }

    /// The store's machine_added records read on from the cursor, to the
    /// feed's end: whether it got there.
    fn read_store(&mut self, api: &Client, reader: &Reader<'_>) -> bool {
        if self.ids.is_none() {
            let Ok(person) = api.user_id() else {
                return false;
            };
            match id_key(api, &person, reader) {
                Ok(Some(ids)) => self.ids = Some(ids),
                // No id key: nothing was ever written to the store.
                Ok(None) => return true,
                Err(()) => return false,
            }
        }
        for _ in 0..64 {
            let page = match api.state_feed(self.since, Duration::ZERO) {
                Ok(p) => p,
                // A cursor past the feed's end: read it again from 0.
                Err(e) if e.status == 422 && self.since != 0 => {
                    (self.since, self.records) = (0, HashMap::new());
                    continue;
                }
                Err(_) => return false,
            };
            for r in page
                .records
                .into_iter()
                .filter(|r| r.kind == Wire::MachineAdded)
            {
                self.records.insert(r.id.clone(), r);
            }
            if page.next > self.since {
                self.since = page.next;
            }
            if !page.more {
                return true;
            }
        }
        false
    }
}

/// The store's id key: none when there is none, an error when it could not
/// be read or does not open.
fn id_key(api: &Client, person: &str, reader: &Reader<'_>) -> Result<Option<IdKey>, ()> {
    match Registry(api).get(RecordKind::StoreIdKey, 0) {
        Ok(Fetched::Record(row)) => id_key::open(&row.sealed, row.revision, person, reader)
            .map(Some)
            .map_err(|_| ()),
        Ok(Fetched::Absent) => Ok(None),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_how_and_by_whom_or_that_it_is_unknown() {
        let a = |how, by| MachineAdded {
            device: String::new(),
            added: 3,
            how,
            by,
        };
        assert_eq!(
            line("studio", None),
            "studio joined (how unknown). Not you? gruntas machines remove studio"
        );
        assert_eq!(
            line("studio", Some(&a(How::Code, By::Unknown))),
            "studio joined (code). Not you? gruntas machines remove studio"
        );
        assert_eq!(
            line("studio", Some(&a(How::Ssh, By::Person))),
            "studio joined (ssh). Not you? gruntas machines remove studio"
        );
        let agent = By::Agent {
            harness: "claude".into(),
            session: "ab-1\u{202e}; rm".into(),
        };
        assert_eq!(
            line("studio", Some(&a(How::Ssh, agent))),
            "studio joined (ssh, by Claude Code in session ab-1rm). Not you? gruntas machines remove studio"
        );
        assert!(line("-x", None).starts_with("'-x' joined"));
    }

    /// The correctness and security reviews: line 1 quotes every name
    /// that is not a plain word, so a name can't word the toast itself,
    /// and keeps to 72 columns for the longest names, cutting the longest
    /// first; the command stays whole, or names the list when it can't.
    #[test]
    fn the_toast_quotes_and_fits_every_name() {
        let fits = |t: &str| t.lines().all(|l| gruntas_client::board::width(l) <= WIDTH);
        assert_eq!(
            link_toast("studio", "Safari", "laptop"),
            "! studio joined · approved in Safari on laptop\n→ Not you? Remove it:\n    gruntas machines remove studio"
        );
        let spoof = link_toast(
            "x joined · approved in Chrome on desk",
            "Chrome on arch",
            "laptop",
        );
        let first = spoof.lines().next().unwrap();
        assert!(
            first == "! 'x joined · approved…' joined · approved in 'Chrome on arch' on laptop",
            "{first}"
        );
        assert!(fits(&spoof), "{spoof}");
        let long = "m".repeat(64);
        for (n, c, m) in [
            (long.as_str(), "Safari", "laptop"),
            ("studio", long.as_str(), long.as_str()),
            (long.as_str(), long.as_str(), long.as_str()),
        ] {
            let t = link_toast(n, c, m);
            assert!(fits(&t), "{t}");
            assert_eq!(t.lines().count(), 3, "{t}");
            assert_eq!(t.matches('→').count(), 1);
        }
        // A name whose command fits is named whole; one that doesn't sends
        // the person to the list, never to a cut name.
        let edge = "e".repeat(WIDTH - REMOVE.len());
        assert!(link_toast(&edge, "Safari", "laptop").ends_with(&format!("remove {edge}")));
        let over = format!("{edge}e");
        let t = link_toast(&over, "Safari", "laptop");
        assert!(
            t.ends_with("Remove it from your machines:\n    gruntas machines")
                && !t.contains("remove e"),
            "{t}"
        );
        // The cut is marked, inside the quotes.
        assert!(link_toast(&long, &long, &long).contains("…'"));
    }

    #[test]
    fn a_hostile_name_stays_one_word_in_the_toast() {
        let removal = |name| {
            link_toast(name, "Safari", "laptop")
                .lines()
                .last()
                .unwrap()
                .trim()
                .to_string()
        };
        assert_eq!(removal("studio-2"), "gruntas machines remove studio-2");
        assert_eq!(removal("a b"), "gruntas machines remove 'a b'");
        assert_eq!(
            removal("x$(reboot)"),
            "gruntas machines remove 'x$(reboot)'"
        );
        assert_eq!(removal("x;reboot"), "gruntas machines remove 'x;reboot'");
        assert_eq!(removal("it's"), "gruntas machines remove 'it'\\''s'");
    }
}
