//! The names a person gives their machines (the machine names spec, D1–D8,
//! D11; R-NAME-1, R-NAME-2, R-NAME-3): one sealed, signed person record
//! holding, per machine by device id, an optional display name and up to
//! `MAX_ALIASES` aliases; the rules a name and an alias are held to; and
//! the resolver that turns what a person or an agent typed into a machine.
//!
//! A machine's **chain name** (the one it joined the signed device list
//! with) never changes and always resolves. Its **display name** is free
//! text the person chose (`check_name`, D5); its **handle** is always
//! derived from that (`handle`, D4), never edited on its own; an **alias**
//! is another handle (`check_alias`). With no display name a machine shows
//! its **Tailscale default**, the first label of its MagicDNS name
//! (`tailscale_default`, D7), else its chain name. A Tailscale default that
//! is a generic host name (`generic_host`, Onboarding A's D4) is never
//! shown: the raw host name it comes from is what the clean name the
//! machine joined with replaced.
//!
//! **The record** (`Names`) is a person record of kind `machine_names`
//! (`assistant::RecordKind::MachineNames`), riding the person records'
//! conditional write: a write names the revision it replaces, and of two
//! concurrent ones the second is refused as a conflict, so `write` reads
//! again, re-checks collisions and retries once (R-NAME-3). It is sealed to
//! the person's devices under the user key (`e2e::Label::MachineNames`,
//! bound to the person), padded to a multiple of `store::PAD_UNIT`, and
//! signed inside the seal by the device that wrote it over its revision,
//! the SHA-256 of the sealed revision it replaces, the signer, the person
//! and its body (`signed_message`). A reader holds it to the central
//! store's pins (`store::Pin`): a lower revision than the pinned one is a
//! rollback, the pinned revision with other bytes a fork, and the next
//! revision not chaining from the pinned one a broken chain; each is
//! refused (`store::Refusal`) and the reader keeps the last good one. The
//! registry sees only the person record's envelope: kind, revision, the
//! writing device and the sealed size.
//!
//! **Uniqueness** (D6): every handle, alias, chain name and Tailscale
//! default is unique across the person's machines, case-insensitively; a
//! change that would introduce a clash is refused naming the machine that
//! already answers to it and as what (Onboarding A's D5). A machine's
//! former handle is no clash: a change that takes it takes it, and the
//! machine that had it stops answering to it. **Resolution** (D8) matches a reference against
//! every machine's handle, aliases, chain name and Tailscale default, in
//! that order, case-insensitively; a reference matching two machines
//! (which concurrent writes or a Tailscale rename can leave) is refused
//! naming both, never guessed.
//!
//! **History** (D11): each change records who made it and when, keeps the
//! names it replaced so `Change::Undo` can restore them once, and keeps a
//! replaced handle as an alias for `RETIRED_SECONDS`, until another of the
//! person's machines takes it.
//!
//! Every function here runs natively and in WebAssembly against the shared
//! vectors (`tests/fixtures/machine_names_vectors.json`), so a browser
//! refuses exactly what the CLI refuses, with the same words.

use crate::assistant::{Fetched, PutError, RecordKind, RecordStore, StoreRefusal};
use crate::device_chain::{Kind as DeviceKind, refused_in_name};
use crate::e2e::{self, DeviceId, Label, StoreSignature};
use crate::store::{PAD_UNIT, Pin, Reader, Refusal, Writer, sealed_hash};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// The aliases a machine takes (D3).
pub const MAX_ALIASES: usize = 8;
/// A display name, in characters (D5).
pub const MAX_NAME: usize = 64;
/// A handle, in characters (D4).
pub const MAX_HANDLE: usize = 32;
/// How long a replaced handle still resolves as an alias (D11): 7 days.
pub const RETIRED_SECONDS: i64 = 7 * 24 * 60 * 60;
/// The record format this build writes and reads.
pub const FORMAT: u32 = 1;
/// The names record's tag in its signature, apart from every store `Kind`
/// (1–9) and the id key record's (0x20).
const NAMES_TAG: u8 = 0x21;

/// The whole record (R-NAME-1): each machine's names, by device id in
/// lowercase hex. A machine with no entry has none chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Names {
    #[serde(default)]
    pub machines: BTreeMap<String, Entry>,
}

/// One machine's names and their history.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// The display name, when the person chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The aliases, each a handle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Handles a change replaced, each resolving as an alias until its
    /// time (D11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired: Vec<Retired>,
    /// The names before the last change, which `Change::Undo` restores
    /// once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    /// Who made the last change, and when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<Changed>,
}

/// A replaced handle, and until when it still resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retired {
    pub handle: String,
    /// RFC 3339.
    pub until: String,
}

/// The names a change replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Previous {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

/// Who made a change (D11), and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub by: ChangedBy,
    /// RFC 3339.
    pub at: String,
}

/// Who made a change: the person at a terminal on a device, a session
/// (an agent) on a device, or the person in a browser device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChangedBy {
    Person { device: String },
    Session { device: String, session: String },
    Browser { device: String },
}

impl fmt::Display for ChangedBy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChangedBy::Person { .. } => f.write_str("you"),
            ChangedBy::Session { session, .. } => write!(
                f,
                "session {}…",
                session.chars().take(4).collect::<String>()
            ),
            ChangedBy::Browser { .. } => f.write_str("a browser"),
        }
    }
}

/// A machine as the resolver and the collision check know it: its device
/// id in lowercase hex, its chain name, and its Tailscale default when it
/// reports a MagicDNS name (`tailscale_default`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub device: String,
    pub chain_name: String,
    pub tailscale: Option<String>,
}

/// Why a name, an alias or a change was refused, each with its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameRefusal {
    /// Not 1–64 characters: a name's, or an alias's.
    Length { what: &'static str, chars: usize },
    /// A control, bidirectional or invisible character.
    Character,
    /// Nothing is left of it as a handle.
    EmptyHandle { given: String },
    /// Its handle is reserved.
    Reserved { handle: String },
    /// A ninth alias.
    TooManyAliases { machine: String },
    /// Another machine already answers to it, `how`: by its name (its
    /// handle), an alias, the name it joined with or its Tailscale name.
    Taken {
        handle: String,
        machine: String,
        how: Matched,
    },
    /// The machine has no such alias.
    NotAnAlias { alias: String, machine: String },
    /// Nothing to undo.
    NothingToUndo { machine: String },
    /// No chosen name to clear.
    NothingToClear { machine: String },
    /// The device is not one of the person's machines.
    UnknownMachine { device: String },
}

impl NameRefusal {
    /// A stable code, for JSON and the shared vectors.
    pub fn code(&self) -> &'static str {
        match self {
            NameRefusal::Length { .. } => "name_length",
            NameRefusal::Character => "name_character",
            NameRefusal::EmptyHandle { .. } => "empty_handle",
            NameRefusal::Reserved { .. } => "reserved_handle",
            NameRefusal::TooManyAliases { .. } => "too_many_aliases",
            NameRefusal::Taken { .. } => "name_taken",
            NameRefusal::NotAnAlias { .. } => "not_an_alias",
            NameRefusal::NothingToUndo { .. } => "nothing_to_undo",
            NameRefusal::NothingToClear { .. } => "nothing_to_clear",
            NameRefusal::UnknownMachine { .. } => "unknown_machine",
        }
    }
}

impl fmt::Display for NameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NameRefusal::Length { what, chars } => {
                write!(f, "{what} is 1–{MAX_NAME} characters; this one is {chars}.")
            }
            NameRefusal::Character => f.write_str(
                "A machine's name can't have a control, bidirectional or invisible character.",
            ),
            NameRefusal::EmptyHandle { given } => write!(
                f,
                "\"{}\" leaves no handle to type: use some letters or digits.",
                given.escape_debug()
            ),
            NameRefusal::Reserved { handle } => write!(
                f,
                "\"{handle}\" is reserved: gruntas uses it for itself (any, any-…, desktop)."
            ),
            NameRefusal::TooManyAliases { machine } => write!(
                f,
                "{machine} already has {MAX_ALIASES} aliases, the most a machine takes: remove one first."
            ),
            NameRefusal::Taken {
                handle,
                machine,
                how: Matched::Handle,
            } => write!(f, "\"{handle}\" is already the name of {machine}."),
            NameRefusal::Taken {
                handle,
                machine,
                how: Matched::Alias,
            } => write!(f, "\"{handle}\" is already an alias of {machine}."),
            NameRefusal::Taken {
                handle,
                machine,
                how: Matched::ChainName,
            } => write!(f, "\"{handle}\" is already the name {machine} joined with."),
            NameRefusal::Taken {
                handle,
                machine,
                how: Matched::Tailscale,
            } => write!(
                f,
                "\"{handle}\" is already the Tailscale name of {machine}."
            ),
            NameRefusal::NotAnAlias { alias, machine } => {
                write!(f, "{machine} has no alias \"{alias}\".")
            }
            NameRefusal::NothingToUndo { machine } => write!(f, "{machine} has no change to undo."),
            NameRefusal::NothingToClear { machine } => write!(
                f,
                "{machine} has no name of yours to clear: it shows its default name."
            ),
            NameRefusal::UnknownMachine { device } => {
                write!(f, "No machine of yours has device id {device}.")
            }
        }
    }
}

impl std::error::Error for NameRefusal {}

/// The handle derived from `name` (D4): lowercased, letters with accents
/// folded to ASCII, every other character `-`, runs of `-` collapsed, the
/// ends trimmed, at most `MAX_HANDLE` characters. May be empty.
pub fn handle(name: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::new();
    for c in name
        .nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
    {
        let folded = fold(c);
        for f in folded.chars() {
            if f.is_ascii_alphanumeric() {
                out.push(f.to_ascii_lowercase());
            } else if !out.ends_with('-') {
                out.push('-');
            }
        }
    }
    let trimmed: String = out.trim_matches('-').chars().take(MAX_HANDLE).collect();
    trimmed.trim_end_matches('-').to_owned()
}

/// What a letter no decomposition reaches folds to: the strokes, ligatures
/// and the sharp s of the Latin alphabets. Anything else stays as it is.
fn fold(c: char) -> std::borrow::Cow<'static, str> {
    let s = match c {
        'ł' | 'Ł' => "l",
        'ø' | 'Ø' => "o",
        'đ' | 'Đ' | 'ð' | 'Ð' => "d",
        'ß' | 'ẞ' => "ss",
        'æ' | 'Æ' => "ae",
        'œ' | 'Œ' => "oe",
        'þ' | 'Þ' => "th",
        'ı' => "i",
        'ħ' | 'Ħ' => "h",
        _ => return std::borrow::Cow::Owned(c.to_string()),
    };
    std::borrow::Cow::Borrowed(s)
}

/// Whether `handle` is reserved (D5): `any`, anything starting `any-`, and
/// `desktop`, which `host` and the browser device use.
pub fn reserved(handle: &str) -> bool {
    handle == "any" || handle.starts_with("any-") || handle == "desktop"
}

/// The text rule (D5): 1–`MAX_NAME` characters, no control, bidirectional
/// or invisible character — the device chain's.
fn text_rule(what: &'static str, s: &str) -> Result<(), NameRefusal> {
    let chars = s.chars().count();
    if chars == 0 || chars > MAX_NAME {
        return Err(NameRefusal::Length { what, chars });
    }
    if s.chars().any(|c| c.is_control() || refused_in_name(c)) {
        return Err(NameRefusal::Character);
    }
    Ok(())
}

/// A handle of `given`, held to D5: not empty, not reserved.
fn usable_handle(given: &str) -> Result<String, NameRefusal> {
    let h = handle(given);
    if h.is_empty() {
        return Err(NameRefusal::EmptyHandle {
            given: given.to_owned(),
        });
    }
    if reserved(&h) {
        return Err(NameRefusal::Reserved { handle: h });
    }
    Ok(h)
}

/// `name` held to D5 as a display name: its handle, or why not.
pub fn check_name(name: &str) -> Result<String, NameRefusal> {
    text_rule("A machine's name", name)?;
    usable_handle(name)
}

/// `alias` held to the same rule (D4: an alias is a handle): the handle
/// it is kept as (`Studio` is kept as `studio`), or why not.
pub fn check_alias(alias: &str) -> Result<String, NameRefusal> {
    text_rule("An alias", alias)?;
    usable_handle(alias)
}

/// The Tailscale default of a machine whose MagicDNS name is `dns_name`
/// (D7): its first label (`primevise-arch.tail8b1d70.ts.net` gives
/// `primevise-arch`). None when there is none.
pub fn tailscale_default(dns_name: &str) -> Option<String> {
    let first = dns_name
        .trim()
        .trim_end_matches('.')
        .split('.')
        .next()
        .unwrap_or("");
    (!first.is_empty() && text_rule("A Tailscale name", first).is_ok()).then(|| first.to_owned())
}

/// Host names that say nothing of whose machine it is (Onboarding A's D4,
/// a closed list), each a prefix once lowercased and `.local` or
/// `.localdomain` is off; and whole names. `cli::machine` keeps the same
/// lists for the lean build, which has no core (its tests hold them equal).
pub const GENERIC_HOST_PREFIXES: [&str; 5] =
    ["desktop-", "macbook-pro", "macbook-air", "imac", "mac-mini"];
pub const GENERIC_HOST_NAMES: [&str; 4] = ["localhost", "ubuntu", "debian", "raspberrypi"];

/// Whether `host` (a host name, or a MagicDNS label made from one) is on
/// D4's closed generic list.
pub fn generic_host(host: &str) -> bool {
    let lower = host.trim().to_lowercase();
    let bare = match lower.rsplit_once('.') {
        Some((head, "local" | "localdomain")) => head,
        _ => &lower,
    };
    bare.is_empty()
        || GENERIC_HOST_NAMES.contains(&bare)
        || GENERIC_HOST_PREFIXES.iter().any(|p| bare.starts_with(p))
}

/// Two names are one name, case aside (D6, D8): equal once each is
/// lowercased, so `ŽALIAS-PC` and `žalias-pc` meet too. A rule of this
/// record only, never of the device list's validity (which folds ASCII
/// alone, `device_chain::same_name`).
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// How a reference matched a machine (D8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Matched {
    Handle,
    Alias,
    ChainName,
    Tailscale,
}

impl Matched {
    pub fn code(self) -> &'static str {
        match self {
            Matched::Handle => "handle",
            Matched::Alias => "alias",
            Matched::ChainName => "chainName",
            Matched::Tailscale => "tailscale",
        }
    }
}

/// A machine as every surface shows it (R-NAME-4, R-NAME-6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub device: String,
    /// The display name, else the Tailscale default unless it is a generic
    /// host name (D4), else the chain name.
    pub name: String,
    /// Whether `name` is one the person chose.
    pub chosen: bool,
    /// The handle derived from `name`; none when nothing usable is left of
    /// it (a chain name of symbols only, say), and the machine still
    /// answers to its chain name.
    pub handle: Option<String>,
    pub aliases: Vec<String>,
    /// Handles a change replaced that still resolve.
    pub retired: Vec<String>,
    pub chain_name: String,
    pub tailscale: Option<String>,
}

impl View {
    /// Every name the machine answers to, with how (D8's order).
    pub fn answers_to(&self) -> Vec<(Matched, &str)> {
        let mut all = Vec::new();
        all.extend(self.handle.as_deref().map(|h| (Matched::Handle, h)));
        all.extend(
            self.aliases
                .iter()
                .chain(&self.retired)
                .map(|a| (Matched::Alias, a.as_str())),
        );
        all.push((Matched::ChainName, self.chain_name.as_str()));
        all.extend(self.tailscale.as_deref().map(|t| (Matched::Tailscale, t)));
        all
    }

    /// What a person types to reach it: its handle, else its chain name.
    pub fn typed(&self) -> &str {
        self.handle.as_deref().unwrap_or(&self.chain_name)
    }
}

fn live(r: &Retired, now: Timestamp) -> bool {
    r.until.parse::<Timestamp>().is_ok_and(|until| until > now)
}

impl Names {
    /// `m` as it shows at `now` under this record.
    pub fn view(&self, m: &Machine, now: Timestamp) -> View {
        let entry = self.machines.get(&m.device);
        let chosen = entry.and_then(|e| e.name.clone());
        // A generic Tailscale default is the raw host name (D4): the name
        // the machine joined with shows instead.
        let tailscale = m.tailscale.clone().filter(|t| !generic_host(t));
        let name = chosen
            .clone()
            .or(tailscale)
            .unwrap_or_else(|| m.chain_name.clone());
        View {
            device: m.device.clone(),
            handle: usable_handle(&name).ok(),
            chosen: chosen.is_some(),
            name,
            aliases: entry.map(|e| e.aliases.clone()).unwrap_or_default(),
            retired: entry
                .map(|e| {
                    e.retired
                        .iter()
                        .filter(|r| live(r, now))
                        .map(|r| r.handle.clone())
                        .collect()
                })
                .unwrap_or_default(),
            chain_name: m.chain_name.clone(),
            tailscale: m.tailscale.clone(),
        }
    }

    /// The machine `reference` names among `machines` (D8, R-NAME-5), and
    /// how it matched: by handle, alias, chain name or Tailscale default,
    /// case-insensitively. Refused when none answers to it, listing what
    /// does, or when two do, naming both.
    pub fn resolve<'m>(
        &self,
        reference: &str,
        machines: &'m [Machine],
        now: Timestamp,
    ) -> Result<(&'m Machine, Matched), ResolveError> {
        let wanted = reference.trim();
        let views: Vec<View> = machines.iter().map(|m| self.view(m, now)).collect();
        let mut hits: Vec<(usize, Matched)> = Vec::new();
        for (i, v) in views.iter().enumerate() {
            if let Some(how) = v
                .answers_to()
                .into_iter()
                .filter(|(_, n)| same(n, wanted))
                .map(|(how, _)| how)
                .min()
            {
                hits.push((i, how));
            }
        }
        hits.sort_by_key(|(i, how)| (*how, *i));
        match hits.as_slice() {
            [(i, how)] => Ok((&machines[*i], *how)),
            [] => Err(ResolveError::Unknown {
                reference: wanted.to_owned(),
                valid: views.iter().map(|v| v.typed().to_owned()).collect(),
            }),
            many => {
                // Each by its shown name, unless two show alike: then by
                // their chain names, which the device list keeps apart.
                let shown: Vec<String> = many.iter().map(|(i, _)| views[*i].name.clone()).collect();
                let alike = shown
                    .iter()
                    .enumerate()
                    .any(|(i, a)| shown[..i].iter().any(|b| same(a, b)));
                let machines = if alike {
                    many.iter()
                        .map(|(i, _)| views[*i].chain_name.clone())
                        .collect()
                } else {
                    shown
                };
                Err(ResolveError::Ambiguous {
                    reference: wanted.to_owned(),
                    machines,
                })
            }
        }
    }

    /// `change` made to the machine `device` by `by` at `now` (D3–D6,
    /// D11), checked against `machines`, the person's machines: what it
    /// became, or why not, and the record left as it was.
    pub fn apply(
        &mut self,
        device: &str,
        change: &Change,
        by: &ChangedBy,
        now: Timestamp,
        machines: &[Machine],
    ) -> Result<Applied, NameRefusal> {
        let machine = machines
            .iter()
            .find(|m| m.device == device)
            .ok_or_else(|| NameRefusal::UnknownMachine {
                device: device.to_owned(),
            })?;
        let mut next = self.clone();
        next.prune(now);
        let before = next.view(machine, now);
        let entry = next.machines.entry(device.to_owned()).or_default();
        let snapshot = Previous {
            name: entry.name.clone(),
            aliases: entry.aliases.clone(),
        };
        edit(entry, change, &before)?;
        if !matches!(change, Change::Undo)
            && entry.name == snapshot.name
            && entry.aliases == snapshot.aliases
            && entry.retired.len() == before.retired.len()
        {
            // Nothing changed: nothing written, rung or made undoable, so
            // the undo of the change before stays.
            return Ok(Applied {
                change: change.clone(),
                after: before.clone(),
                before,
                by: by.clone(),
                unchanged: true,
            });
        }
        entry.previous = match change {
            Change::Undo => None,
            _ => Some(snapshot),
        };
        entry.changed = Some(Changed {
            by: by.clone(),
            at: now.to_string(),
        });
        let after = next.view(machine, now);
        retire(
            next.machines.get_mut(device).expect("just edited"),
            &before,
            &after,
            now,
        );
        let after = next.view(machine, now);
        next.collisions(&before, &after, machines, now)?;
        *self = next;
        Ok(Applied {
            change: change.clone(),
            before,
            after,
            by: by.clone(),
            unchanged: false,
        })
    }

    /// Retired handles past their time dropped.
    fn prune(&mut self, now: Timestamp) {
        for e in self.machines.values_mut() {
            e.retired.retain(|r| live(r, now));
        }
    }

    /// The names `after` answers to that `before` did not, each refused
    /// when another machine answers to it now, naming it and as what (D6;
    /// Onboarding A's D5); and taken from another machine whose former
    /// handle it is, which then stops answering to it.
    fn collisions(
        &mut self,
        before: &View,
        after: &View,
        machines: &[Machine],
        now: Timestamp,
    ) -> Result<(), NameRefusal> {
        let had: Vec<&str> = before.answers_to().into_iter().map(|(_, n)| n).collect();
        let others: Vec<View> = machines
            .iter()
            .filter(|m| m.device != after.device)
            .map(|m| self.view(m, now))
            .collect();
        let new: Vec<&str> = after
            .answers_to()
            .into_iter()
            .map(|(_, n)| n)
            .filter(|n| !had.iter().any(|h| same(h, n)))
            .collect();
        for n in &new {
            for o in &others {
                // Only a former handle is free to take: the same name as a
                // live alias, handle or Tailscale name still answers.
                let former = |how: Matched, x: &str| {
                    how == Matched::Alias
                        && o.retired.iter().any(|r| same(r, x))
                        && !o.aliases.iter().any(|a| same(a, x))
                };
                if let Some((how, _)) = o
                    .answers_to()
                    .into_iter()
                    .filter(|(how, x)| !former(*how, x))
                    .find(|(_, x)| same(x, n))
                {
                    return Err(NameRefusal::Taken {
                        handle: (*n).to_owned(),
                        machine: o.name.clone(),
                        how,
                    });
                }
            }
        }
        for o in &others {
            if let Some(e) = self.machines.get_mut(&o.device) {
                e.retired
                    .retain(|r| !new.iter().any(|n| same(n, &r.handle)));
            }
        }
        Ok(())
    }

    /// Whether every entry holds to the rules a reader holds a record to:
    /// device ids of hex, names and aliases within D3–D5, aliases kept as
    /// handles. Collisions are not checked here: concurrent writes may
    /// leave one, and the resolver refuses what it makes ambiguous.
    fn check(&self) -> Result<(), String> {
        for (device, e) in &self.machines {
            if device.len() != 32
                || e2e::unhex(device).is_none()
                || device.bytes().any(|b| b.is_ascii_uppercase())
            {
                return Err(format!("{} is not a device id", device.escape_debug()));
            }
            if let Some(n) = &e.name {
                check_name(n).map_err(|r| r.to_string())?;
            }
            if e.aliases.len() > MAX_ALIASES {
                return Err(format!("device {device} has {} aliases", e.aliases.len()));
            }
            for a in e.aliases.iter().chain(e.retired.iter().map(|r| &r.handle)) {
                if check_alias(a).ok().as_deref() != Some(a.as_str()) {
                    return Err(format!("{} is not a handle", a.escape_debug()));
                }
            }
        }
        Ok(())
    }
}

/// `change` made to `entry`, whose machine showed as `before`.
fn edit(entry: &mut Entry, change: &Change, before: &View) -> Result<(), NameRefusal> {
    match change {
        Change::Rename { name } => {
            check_name(name)?;
            entry.name = Some(name.clone());
        }
        Change::Clear => {
            if entry.name.take().is_none() {
                return Err(NameRefusal::NothingToClear {
                    machine: before.name.clone(),
                });
            }
        }
        Change::Undo => {
            let p = entry
                .previous
                .take()
                .ok_or_else(|| NameRefusal::NothingToUndo {
                    machine: before.name.clone(),
                })?;
            entry.name = p.name;
            entry.aliases = p.aliases;
        }
        Change::AliasAdd { alias } => {
            let a = check_alias(alias)?;
            entry.retired.retain(|r| !same(&r.handle, &a));
            if !entry.aliases.iter().any(|x| same(x, &a)) {
                if entry.aliases.len() >= MAX_ALIASES {
                    return Err(NameRefusal::TooManyAliases {
                        machine: before.name.clone(),
                    });
                }
                entry.aliases.push(a);
            }
        }
        Change::AliasRemove { alias } => {
            let a = handle(alias);
            let (aliases, retired) = (entry.aliases.len(), entry.retired.len());
            entry.aliases.retain(|x| !same(x, &a));
            entry.retired.retain(|r| !same(&r.handle, &a));
            if (aliases, retired) == (entry.aliases.len(), entry.retired.len()) {
                return Err(NameRefusal::NotAnAlias {
                    alias: alias.clone(),
                    machine: before.name.clone(),
                });
            }
        }
    }
    Ok(())
}

/// The handle `before` had, kept as an alias for `RETIRED_SECONDS` when the
/// change took it away (D11); and a retired handle the machine answers to
/// again dropped from the retired.
fn retire(entry: &mut Entry, before: &View, after: &View, now: Timestamp) {
    let kept = |h: &str| {
        after.handle.as_deref().is_some_and(|n| same(n, h))
            || after.aliases.iter().any(|a| same(a, h))
    };
    entry.retired.retain(|r| !kept(&r.handle));
    let still = |h: &str| {
        kept(h)
            || same(&after.chain_name, h)
            || after.tailscale.as_deref().is_some_and(|t| same(t, h))
    };
    if let Some(old) = before
        .handle
        .as_deref()
        .filter(|h| !still(h) && !entry.retired.iter().any(|r| same(&r.handle, h)))
    {
        let until = now
            .checked_add(jiff::SignedDuration::from_secs(RETIRED_SECONDS))
            .unwrap_or(now);
        entry.retired.push(Retired {
            handle: old.to_owned(),
            until: until.to_string(),
        });
    }
}

/// A change to one machine's names (D9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Change {
    /// A new display name.
    Rename {
        name: String,
    },
    /// No display name: the machine shows its default again.
    Clear,
    /// The names before the last change, once.
    Undo,
    AliasAdd {
        alias: String,
    },
    AliasRemove {
        alias: String,
    },
}

/// A change made: the machine before and after it, and who made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub change: Change,
    pub before: View,
    pub after: View,
    pub by: ChangedBy,
    /// It changed nothing (an alias the machine already has, a name it
    /// already shows): nothing is written or rung.
    pub unchanged: bool,
}

impl Applied {
    /// What the change says to whoever made it, naming the handle the name
    /// became (R-NAME-7).
    pub fn message(&self) -> String {
        let (b, a) = (&self.before, &self.after);
        match &self.change {
            Change::Rename { .. } => {
                format!("Renamed {} to \"{}\" ({}).", b.name, a.name, a.typed())
            }
            Change::Clear => format!(
                "Cleared {}'s name: it shows as {} ({}) again.",
                b.name,
                a.name,
                a.typed()
            ),
            Change::Undo => format!("Restored {} to \"{}\" ({}).", b.name, a.name, a.typed()),
            Change::AliasAdd { alias } => format!(
                "{} ({}) now also answers to \"{}\".",
                a.name,
                a.typed(),
                handle(alias)
            ),
            Change::AliasRemove { alias } => format!(
                "{} ({}) no longer answers to \"{}\".",
                a.name,
                a.typed(),
                handle(alias)
            ),
        }
    }

    /// What the ring says to the person (D11): the machine before and
    /// after, and who changed it.
    pub fn ring(&self) -> String {
        let (b, a) = (&self.before, &self.after);
        let verb = match &self.change {
            Change::Rename { .. } => "renamed",
            Change::Clear => "name cleared",
            Change::Undo => "rename undone",
            Change::AliasAdd { .. } => "alias added",
            Change::AliasRemove { .. } => "alias removed",
        };
        match &self.change {
            Change::AliasAdd { alias } => format!(
                "{} now also answers to {} ({verb} by {})",
                a.typed(),
                handle(alias),
                self.by
            ),
            Change::AliasRemove { alias } => format!(
                "{} no longer answers to {} ({verb} by {})",
                a.typed(),
                handle(alias),
                self.by
            ),
            _ => format!("{} is now {} ({verb} by {})", b.name, a.typed(), self.by),
        }
    }
}

/// Why `resolve` named no machine (D8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// No machine answers to it; `valid` is what each answers to.
    Unknown {
        reference: String,
        valid: Vec<String>,
    },
    /// Two or more machines answer to it, each by its shown name.
    Ambiguous {
        reference: String,
        machines: Vec<String>,
    },
}

impl ResolveError {
    pub fn code(&self) -> &'static str {
        match self {
            ResolveError::Unknown { .. } => "unknown_machine",
            ResolveError::Ambiguous { .. } => "ambiguous_machine",
        }
    }
}

/// `a, b and c`.
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Unknown { reference, valid } if valid.is_empty() => write!(
                f,
                "No machine answers to \"{}\": there are no machines.",
                reference.escape_debug()
            ),
            ResolveError::Unknown { reference, valid } => write!(
                f,
                "No machine answers to \"{}\". Name one of: {}.",
                reference.escape_debug(),
                valid.join(", ")
            ),
            ResolveError::Ambiguous {
                reference,
                machines,
            } => {
                let count = if machines.len() == 2 {
                    "two".to_owned()
                } else {
                    machines.len().to_string()
                };
                write!(
                    f,
                    "\"{}\" names {count} machines: {}. Name one by its handle.",
                    reference.escape_debug(),
                    and_list(machines)
                )
            }
        }
    }
}

impl std::error::Error for ResolveError {}

/// The record's plaintext, before sealing and padding.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Signed {
    format: u32,
    revision: u64,
    /// The SHA-256 of the sealed revision it replaces, hex; 64 zeros at
    /// the first.
    previous: String,
    signer: String,
    /// `Names` as JSON, exactly as signed.
    body: String,
    signature: String,
}

/// What the writer signs: `LABEL_STORE_SIGNATURE_V1 ‖ 0x21 ‖ revision (8,
/// big-endian) ‖ previous (32) ‖ signer (16) ‖ SHA-256(person) ‖
/// SHA-256(body)`. Every field is fixed-size, so it reads one way only.
pub fn signed_message(
    person: &str,
    revision: u64,
    previous: &[u8; 32],
    signer: &DeviceId,
    body: &[u8],
) -> Vec<u8> {
    let mut m = e2e::LABEL_STORE_SIGNATURE_V1.to_vec();
    m.push(NAMES_TAG);
    m.extend_from_slice(&revision.to_be_bytes());
    m.extend_from_slice(previous);
    m.extend_from_slice(&signer.0);
    m.extend_from_slice(&sealed_hash(person.as_bytes()));
    m.extend_from_slice(&sealed_hash(body));
    m
}

/// `names` at `revision`, replacing the revision the reader pinned as
/// `previous` (none at the first), signed by the writer, sealed to
/// `person`'s devices under the current generation and padded to a
/// multiple of `PAD_UNIT`.
pub fn seal(
    names: &Names,
    person: &str,
    revision: u64,
    previous: Option<&Pin>,
    by: &Writer<'_>,
) -> Result<Vec<u8>, Refusal> {
    if revision < 1 || (revision == 1) != previous.is_none() {
        return Err(Refusal::BrokenChain { version: revision });
    }
    names.check().map_err(Refusal::Unreadable)?;
    let body = serde_json::to_string(names).expect("the names record encodes");
    let prev = previous.map_or([0u8; 32], |p| p.hash);
    let signature = by
        .signing
        .sign_labelled(
            StoreSignature::Record,
            &signed_message(person, revision, &prev, &by.device, body.as_bytes()),
        )
        .map_err(|e| Refusal::Unreadable(e.0))?;
    let signed = Signed {
        format: FORMAT,
        revision,
        previous: e2e::hex(&prev),
        signer: by.device.to_string(),
        body,
        signature: e2e::hex(&signature),
    };
    let mut plain =
        zeroize::Zeroizing::new(serde_json::to_vec(&signed).expect("the names record encodes"));
    let size = (plain.len() + e2e::PERSON_OVERHEAD).div_ceil(PAD_UNIT) * PAD_UNIT;
    if size > crate::assistant::MAX_SEALED {
        return Err(Refusal::Unreadable(format!(
            "the names record seals to {size} bytes, over the {} a person record takes",
            crate::assistant::MAX_SEALED
        )));
    }
    plain.resize(size - e2e::PERSON_OVERHEAD, b' ');
    e2e::seal_to_person(
        by.keys,
        by.current_generation,
        Label::MachineNames,
        person.as_bytes(),
        &plain,
    )
    .map_err(|e| Refusal::Unreadable(e.0))
}

/// The names record a reader holds: what it says, its revision, the pin
/// the reader keeps from now on, and who signed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub names: Names,
    pub revision: u64,
    pub pin: Pin,
    pub signer: DeviceId,
    /// The user key generation it was sealed under.
    pub generation: u32,
}

/// The names record `sealed`, served at `revision`, opened and checked
/// (R-NAME-1): `person`'s; signed by a device on the reader's list that is
/// not the recovery kit, at the revision the registry serves it at; its
/// entries within the rules; and against the reader's `pin`, refused as a
/// rollback, a fork or a broken chain.
pub fn open(
    sealed: &[u8],
    revision: u64,
    person: &str,
    pin: Option<&Pin>,
    r: &Reader<'_>,
) -> Result<Held, Refusal> {
    let plain = zeroize::Zeroizing::new(
        e2e::open_from_person(sealed, Label::MachineNames, person.as_bytes(), r.keys)
            .map_err(|e| Refusal::Unreadable(e.0))?,
    );
    let signed: Signed = serde_json::from_slice(&plain)
        .map_err(|_| Refusal::Unreadable("the names record does not decode".into()))?;
    if signed.format != FORMAT {
        return Err(Refusal::Unreadable(format!(
            "the names record is format {}, which this build does not read; upgrade gruntas",
            signed.format
        )));
    }
    let signer = DeviceId::parse(&signed.signer)
        .filter(|d| d.to_string() == signed.signer)
        .ok_or_else(|| Refusal::Unreadable("its signer is not a device id".into()))?;
    let listed = r
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == signer && d.kind != DeviceKind::Recovery)
        .ok_or(Refusal::UnlistedSigner {
            signer: signer.to_string(),
        })?;
    let previous: [u8; 32] = e2e::unhex(&signed.previous)
        .filter(|_| signed.previous.len() == 64)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Refusal::Unreadable("its previous hash is not 32 bytes of hex".into()))?;
    let signature = e2e::unhex(&signed.signature)
        .ok_or_else(|| Refusal::Unreadable("its signature is not hex".into()))?;
    listed
        .signing
        .verify_labelled(
            StoreSignature::Record,
            &signature,
            &signed_message(
                person,
                signed.revision,
                &previous,
                &signer,
                signed.body.as_bytes(),
            ),
        )
        .map_err(|_| Refusal::BadSignature {
            signer: signer.to_string(),
        })?;
    let mine = Pin::of(signed.revision, sealed);
    pinned(signed.revision, &previous, &mine, pin)?;
    if signed.revision != revision {
        return Err(Refusal::Unreadable(format!(
            "the names record is signed at revision {} but the registry serves it at {revision}",
            signed.revision
        )));
    }
    let names: Names = serde_json::from_str(&signed.body)
        .map_err(|_| Refusal::Unreadable("the names record's body does not decode".into()))?;
    names.check().map_err(Refusal::Unreadable)?;
    let generation = e2e::person_generation(sealed).map_err(|e| Refusal::Unreadable(e.0))?;
    Ok(Held {
        names,
        revision,
        pin: mine,
        signer,
        generation,
    })
}

/// The chain and pin rules (the central store's, `store::open`'s): the
/// first revision names no previous and every later one does; below the
/// pin is a rollback, the pin with other bytes a fork, the next revision
/// not chaining from the pin a broken chain.
fn pinned(
    revision: u64,
    previous: &[u8; 32],
    mine: &Pin,
    pin: Option<&Pin>,
) -> Result<(), Refusal> {
    if revision < 1 || (revision == 1) != (*previous == [0u8; 32]) {
        return Err(Refusal::BrokenChain { version: revision });
    }
    let Some(p) = pin else { return Ok(()) };
    if revision < p.version {
        return Err(Refusal::Rollback {
            pinned: p.version,
            got: revision,
        });
    }
    if revision == p.version && mine.hash != p.hash {
        return Err(Refusal::Fork { version: revision });
    }
    if p.version.checked_add(1) == Some(revision) && *previous != p.hash {
        return Err(Refusal::BrokenChain { version: revision });
    }
    Ok(())
}

/// Why the names record could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamesError {
    /// The registry refused, or the call failed.
    Store(StoreRefusal),
    /// The record it serves does not open, verify or hold to the pins:
    /// keep the last good one.
    Refused(Refusal),
    /// The change itself is refused.
    Name(NameRefusal),
    /// This device could not seal the record (over the size a person
    /// record takes, or its keys behind the device list's generation).
    Unsealed(Refusal),
    /// Another write landed first twice running (R-NAME-3).
    Conflict { stored: u64 },
}

impl fmt::Display for NamesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NamesError::Store(s) => write!(
                f,
                "the registry did not give the machine names: {}",
                s.message
            ),
            NamesError::Refused(r) => write!(
                f,
                "the machine names the registry serves are refused, and the last good ones kept: {r}"
            ),
            NamesError::Name(n) => n.fmt(f),
            NamesError::Unsealed(r) => {
                write!(f, "this device could not seal your machine names: {r}")
            }
            NamesError::Conflict { stored } => write!(
                f,
                "another change to your machine names landed while this one was written (now revision {stored}); run it again"
            ),
        }
    }
}

impl std::error::Error for NamesError {}

/// The names record as the registry serves it now, opened against `held`,
/// the one this reader holds (R-NAME-1): `held` again when the registry
/// has nothing newer; none when it never had one. A registry that says it
/// has none after this reader pinned one is withholding it: a rollback.
pub fn read(
    store: &dyn RecordStore,
    person: &str,
    held: Option<&Held>,
    r: &Reader<'_>,
) -> Result<Option<Held>, NamesError> {
    match store
        .get(RecordKind::MachineNames, held.map_or(0, |h| h.revision))
        .map_err(NamesError::Store)?
    {
        Fetched::Unchanged => Ok(held.cloned()),
        Fetched::Absent => match held {
            Some(h) => Err(NamesError::Refused(Refusal::Rollback {
                pinned: h.revision,
                got: 0,
            })),
            None => Ok(None),
        },
        Fetched::Record(row) => open(&row.sealed, row.revision, person, held.map(|h| &h.pin), r)
            .map(Some)
            .map_err(NamesError::Refused),
    }
}

/// What one write needs besides the change: the person, the writing
/// device, the reader's keys and list, the person's machines, who makes
/// it and when.
pub struct Context<'a> {
    pub person: &'a str,
    pub writer: &'a Writer<'a>,
    pub reader: &'a Reader<'a>,
    pub machines: &'a [Machine],
    pub by: ChangedBy,
    pub now: Timestamp,
}

/// `change` to the machine `device`, applied to `held` (the record this
/// device holds, none when there is none) and written naming the revision
/// it replaces (R-NAME-3). When another write landed first it reads the
/// record again, applies and checks the change against it, and writes
/// once more; a second conflict is reported.
pub fn write(
    store: &dyn RecordStore,
    held: Option<&Held>,
    device: &str,
    change: &Change,
    cx: &Context<'_>,
) -> Result<(Held, Applied), NamesError> {
    match attempt(store, held, device, change, cx)? {
        Ok(done) => Ok(done),
        Err(_) => {
            let fresh = read(store, cx.person, held, cx.reader)?;
            attempt(store, fresh.as_ref(), device, change, cx)?
                .map_err(|stored| NamesError::Conflict { stored })
        }
    }
}

/// One write: the outcome, or the stored revision on a conflict.
fn attempt(
    store: &dyn RecordStore,
    base: Option<&Held>,
    device: &str,
    change: &Change,
    cx: &Context<'_>,
) -> Result<Result<(Held, Applied), u64>, NamesError> {
    let mut names = base.map(|h| h.names.clone()).unwrap_or_default();
    let applied = names
        .apply(device, change, &cx.by, cx.now, cx.machines)
        .map_err(NamesError::Name)?;
    if applied.unchanged
        && let Some(b) = base
    {
        return Ok(Ok((b.clone(), applied)));
    }
    let replaces = base.map_or(0, |h| h.revision);
    Ok(put(
        store,
        names,
        base.map(|h| &h.pin),
        replaces,
        cx.person,
        cx.writer,
    )?
    .map(|held| (held, applied)))
}

/// `names` written at the revision after `replaces`, chaining from the
/// sealed revision `previous` pins (none at the first): the record held
/// now, or the stored revision on a conflict.
fn put(
    store: &dyn RecordStore,
    names: Names,
    previous: Option<&Pin>,
    replaces: u64,
    person: &str,
    by: &Writer<'_>,
) -> Result<Result<Held, u64>, NamesError> {
    let revision = replaces
        .checked_add(1)
        .ok_or(NamesError::Refused(Refusal::BrokenChain {
            version: replaces,
        }))?;
    let sealed = seal(&names, person, revision, previous, by).map_err(NamesError::Unsealed)?;
    match store.put(RecordKind::MachineNames, &sealed, revision, replaces) {
        Ok(_) => Ok(Ok(Held {
            names,
            revision,
            pin: Pin::of(revision, &sealed),
            signer: by.device,
            generation: by.keys.newest().generation(),
        })),
        Err(PutError::Conflict { stored }) => Ok(Err(stored)),
        Err(PutError::Refused(s)) => Err(NamesError::Store(s)),
    }
}

/// Whether `held` needs signing again by a device on `r`'s list: its signer
/// is no longer on it (removed), or it is sealed under an older generation
/// than the list's, which a removed device still holds.
pub fn stale(held: &Held, r: &Reader<'_>) -> bool {
    let listed = r
        .chain
        .devices()
        .iter()
        .any(|d| d.id() == held.signer && d.kind != DeviceKind::Recovery);
    !listed || held.generation < r.chain.generation()
}

/// `held`, the names this reader already accepted, written again unchanged
/// at the next revision, sealed under the current generation and signed by
/// `by`: what any device on the list does when the record's signer was
/// removed or the user key rotated (`stale`), as the id key is rewrapped,
/// so a removed device neither locks the record nor reads it. A conditional
/// write: when another device got there first, the conflict is reported and
/// the caller reads its write — unless the record stored now is refused
/// only because its signer is not on `r`'s list (a removed device's last
/// write): then the names held are written over it, at the revision after
/// it and chaining from the bytes stored, so a reader that pinned `held`
/// takes it (a jump past its pin) and so does a reader that accepted that
/// last write (the next revision, chaining from its pin), while a reader
/// served another write at that revision still refuses it as a broken
/// chain. The removed device's last change is dropped; the names held,
/// which this reader accepted, are what stays.
pub fn rewrap(
    store: &dyn RecordStore,
    held: &Held,
    person: &str,
    by: &Writer<'_>,
    r: &Reader<'_>,
) -> Result<Held, NamesError> {
    let stored = match put(
        store,
        held.names.clone(),
        Some(&held.pin),
        held.revision,
        person,
        by,
    )? {
        Ok(fresh) => return Ok(fresh),
        Err(stored) => stored,
    };
    let Fetched::Record(row) = store
        .get(RecordKind::MachineNames, held.revision)
        .map_err(NamesError::Store)?
    else {
        return Err(NamesError::Conflict { stored });
    };
    match open(&row.sealed, row.revision, person, Some(&held.pin), r) {
        Err(Refusal::UnlistedSigner { .. }) => put(
            store,
            held.names.clone(),
            Some(&Pin::of(row.revision, &row.sealed)),
            row.revision,
            person,
            by,
        )?
        .map_err(|stored| NamesError::Conflict { stored }),
        _ => Err(NamesError::Conflict { stored }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_fold_accents_and_trim() {
        assert_eq!(handle("Elvinas' Mac"), "elvinas-mac");
        assert_eq!(handle("Žalias Mac"), "zalias-mac");
        assert_eq!(handle("  --Łódź!! Studio--  "), "lodz-studio");
        assert_eq!(handle("🚀"), "");
        assert!(handle(&"a b".repeat(30)).len() <= MAX_HANDLE);
        assert!(!handle(&"ab ".repeat(30)).ends_with('-'));
    }

    #[test]
    fn tailscale_default_is_the_first_label() {
        assert_eq!(
            tailscale_default("primevise-arch.tail8b1d70.ts.net").as_deref(),
            Some("primevise-arch")
        );
        assert_eq!(
            tailscale_default("primevise-arch.tail8b1d70.ts.net.").as_deref(),
            Some("primevise-arch")
        );
        assert_eq!(tailscale_default(""), None);
    }
}
