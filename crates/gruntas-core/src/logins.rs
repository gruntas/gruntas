//! A machine's logins handed to another of the person's machines (the
//! login copy spec, D1, D2, D5, R-LOGIN-6, R-LOGIN-8, R-LOGIN-9;
//! docs/security/crypto.md → Login copy).
//!
//! The target sends the holder a `logins` host command
//! (`host_command::HostCommand::Logins`); the holder's answer
//! (`HostAnswer::Logins`) holds one record and nothing else:
//!
//! ```text
//! body   = 0x01 | u8 len | command id | u16 BE count | count × entry
//! entry  = 0x01 | u8 len | account | kind  | u32 BE len | login
//!        | 0x02 | u8 len | account | reason
//! kind   = 0x01 claude | 0x02 codex
//! reason = 0x01 not_shared | 0x02 not_file | 0x03 too_large | 0x04 unreadable
//! record = seal_to_devices("gruntas/logins/v1", "gruntas/logins/v1-key",
//!                          holder id, holder signing key, [target], body)
//! ```
//!
//! A host command and its answer are sealed to the person's user key, which
//! a browser device holds too, and the device a command says it is from is
//! the registry's word. So the logins get this seal of their own
//! (`e2e::seal_to_devices`: HPKE Base to the recipient's X25519 key, an
//! XChaCha20-Poly1305 body, the sender's Ed25519 signature), with exactly
//! one recipient: the asking machine's device key, which `seal` takes from
//! the holder's own verified device list and never from the request. Only
//! that machine opens it: no browser device, no teammate, no removed
//! device, and not the registry.
//!
//! `open` holds an answer to R-LOGIN-9: its signer is an active machine on
//! the opener's verified list and the machine it asked, its one recipient
//! is the opener, and the command id in the body is the one it sent. An
//! answer moved to another command, or sealed by or for another device,
//! does not open, and a refusal does not say which check failed.
//!
//! A login is opaque (D5): for Claude Code the token its own headless
//! sign-in command makes, for Codex the bytes of its login file. Nothing
//! here parses one, and every byte of one is held in `Login`, which prints
//! a placeholder and is wiped when dropped (R-LOGIN-11).

use crate::device_chain::{Chain, Kind as DeviceKind, refused_in_name};
use crate::e2e::{
    self, DEVICE_RECIPIENT, DEVICES_OVERHEAD, DeviceId, DeviceKey, Error, SigningKey,
};
use zeroize::Zeroizing;

/// The label the body is sealed and signed under.
pub const LABEL_LOGINS_V1: &[u8] = b"gruntas/logins/v1";
/// The label the content key is wrapped to the recipient under.
pub const LABEL_LOGINS_V1_KEY: &[u8] = b"gruntas/logins/v1-key";

/// The body's version byte.
pub const BODY_V1: u8 = 1;
/// The most bytes a sealed record is: what fits, as hex in a `logins`
/// answer, in a command's answer record (`host_command::MAX_RECORD`).
pub const MAX_SEALED: usize = 31 * 1024;
/// The longest account name, in bytes.
pub const MAX_ACCOUNT: usize = 255;
/// The longest command id a body binds, in bytes.
pub const MAX_ID: usize = 64;
/// The most account names a `logins` command carries.
pub const MAX_HAVE: usize = 256;

const ENTRY_LOGIN: u8 = 1;
const ENTRY_NOT_SHARED: u8 = 2;

/// What `Login` prints for its bytes.
pub const PLACEHOLDER: &str = "<login>";

/// A login's bytes: opaque, never printed, wiped from memory when dropped.
/// `{}` and `{:?}` give `PLACEHOLDER`.
pub struct Login(Zeroizing<Vec<u8>>);

impl Login {
    pub fn new(bytes: Vec<u8>) -> Login {
        Login(Zeroizing::new(bytes))
    }

    /// The bytes, for the vendor CLI that uses them and the seal that
    /// carries them: never for a message.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PLACEHOLDER)
    }
}

impl std::fmt::Display for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PLACEHOLDER)
    }
}

/// Whether two logins are the same bytes, in time that does not depend on
/// where they first differ.
impl PartialEq for Login {
    fn eq(&self, other: &Login) -> bool {
        use subtle::ConstantTimeEq as _;
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for Login {}

/// Which vendor CLI a login is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
        }
    }

    fn byte(self) -> u8 {
        match self {
            Kind::Claude => 1,
            Kind::Codex => 2,
        }
    }

    fn of(b: u8) -> Option<Kind> {
        [Kind::Claude, Kind::Codex]
            .into_iter()
            .find(|k| k.byte() == b)
    }
}

/// Why the holder hands no login over for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A Claude Code account with no shared token on the holder.
    NotShared,
    /// A Codex account whose login is not kept in a file there.
    NotFile,
    /// A login that did not fit this answer: the next copy fetches it.
    TooLarge,
    /// A Codex account whose login file is there and could not be read.
    Unreadable,
}

impl Reason {
    pub const ALL: [Reason; 4] = [
        Reason::NotShared,
        Reason::NotFile,
        Reason::TooLarge,
        Reason::Unreadable,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Reason::NotShared => "not_shared",
            Reason::NotFile => "not_file",
            Reason::TooLarge => "too_large",
            Reason::Unreadable => "unreadable",
        }
    }

    fn byte(self) -> u8 {
        match self {
            Reason::NotShared => 1,
            Reason::NotFile => 2,
            Reason::TooLarge => 3,
            Reason::Unreadable => 4,
        }
    }

    fn of(b: u8) -> Option<Reason> {
        Reason::ALL.into_iter().find(|r| r.byte() == b)
    }
}

/// One account in an answer: its login, or why there is none.
///
/// An account's name is held to what `providers add` takes for one
/// (`account_fits`), since the target makes a directory from it. Nothing
/// here ties `kind` to the name, which is the holder's word for an account
/// of its own: the installer holds a `Login`'s name to the one `providers
/// add` would give an account of that kind before it writes anything, and
/// names the account not installed otherwise.
#[derive(Debug, PartialEq, Eq)]
pub enum Entry {
    Login {
        account: String,
        kind: Kind,
        login: Login,
    },
    NotShared {
        account: String,
        reason: Reason,
    },
}

impl Entry {
    pub fn account(&self) -> &str {
        match self {
            Entry::Login { account, .. } | Entry::NotShared { account, .. } => account,
        }
    }
}

/// What a holder answers: every account it has that the asker did not
/// leave out, in account-name order once sealed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub entries: Vec<Entry>,
}

fn err(s: &str) -> Error {
    Error(s.to_string())
}

fn refused() -> Error {
    err(
        "the logins answer does not check out: it was changed, or was not sealed by the machine asked, for this machine and this command. Nothing is written",
    )
}

/// Whether `s` is an account name an answer or a `logins` command carries:
/// 1 to `MAX_ACCOUNT` bytes, with no control character and none a device
/// list refuses in a name (it is shown on a person's screen), and nothing
/// `providers add` refuses in one: no `/`, no `\`, no white space,
/// and not `.` or `..`. The target makes an account's directory from its
/// name, so a name that could leave the accounts directory is no name.
pub fn account_fits(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ACCOUNT
        && !matches!(s, "." | "..")
        && !s.chars().any(|c| {
            c == '/' || c == '\\' || c.is_whitespace() || c.is_control() || refused_in_name(c)
        })
}

fn id_fits(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.bytes().all(|b| b.is_ascii_graphic())
}

/// What an entry adds to a body when it is only named: a not-shared
/// account, or a login named `too_large`.
fn named_len(e: &Entry) -> usize {
    2 + e.account().len() + 1
}

/// What carrying a login adds over naming it.
fn carried_len(login: &Login) -> usize {
    4 + login.len()
}

/// Which of `sorted` are carried when the entries have `room` bytes: every
/// entry is named, and each login, in order, is carried when it still fits.
/// None when the names alone do not fit.
fn fit(sorted: &[&Entry], room: usize) -> Option<Vec<bool>> {
    let mut left = room.checked_sub(sorted.iter().map(|e| named_len(e)).sum())?;
    Some(
        sorted
            .iter()
            .map(|e| match e {
                Entry::Login { login, .. } if carried_len(login) <= left => {
                    left -= carried_len(login);
                    true
                }
                _ => false,
            })
            .collect(),
    )
}

/// What the entries add to a body, each login carried or not as `carried`
/// says.
fn entries_len(sorted: &[&Entry], carried: &[bool]) -> usize {
    sorted
        .iter()
        .zip(carried)
        .map(|(e, c)| match e {
            Entry::Login { login, .. } if *c => named_len(e) + carried_len(login),
            _ => named_len(e),
        })
        .sum()
}

/// The body for the command `id` (lower case already): each login of
/// `sorted` carried when `carried` says so, else named `too_large`. Built
/// in one allocation, wiped when dropped.
fn body(sorted: &[&Entry], id: &str, carried: &[bool]) -> Zeroizing<Vec<u8>> {
    let mut v = Zeroizing::new(Vec::with_capacity(
        2 + id.len() + 2 + entries_len(sorted, carried),
    ));
    v.push(BODY_V1);
    v.push(id.len() as u8);
    v.extend_from_slice(id.as_bytes());
    v.extend_from_slice(&(sorted.len() as u16).to_be_bytes());
    let named = |v: &mut Vec<u8>, tag: u8, account: &str| {
        v.push(tag);
        v.push(account.len() as u8);
        v.extend_from_slice(account.as_bytes());
    };
    for (e, c) in sorted.iter().zip(carried) {
        match e {
            Entry::Login {
                account,
                kind,
                login,
            } if *c => {
                named(&mut v, ENTRY_LOGIN, account);
                v.push(kind.byte());
                v.extend_from_slice(&(login.len() as u32).to_be_bytes());
                v.extend_from_slice(login.expose());
            }
            Entry::Login { account, .. } => {
                named(&mut v, ENTRY_NOT_SHARED, account);
                v.push(Reason::TooLarge.byte());
            }
            Entry::NotShared { account, reason } => {
                named(&mut v, ENTRY_NOT_SHARED, account);
                v.push(reason.byte());
            }
        }
    }
    v
}

/// `answer`, the holder `me`'s answer to the `logins` command `id` from
/// `asker`, sealed to `asker` alone (R-LOGIN-6, R-LOGIN-8). The recipient's
/// key is the one `chain`, the holder's own verified device list, holds for
/// `asker`: an active machine on it (never a browser, the recovery device,
/// a removed device or the holder itself), else nothing is sealed. `me` is
/// the holder's device id and signing key.
///
/// The entries are sealed in account-name order. When the record would be
/// over `MAX_SEALED`, it carries the logins that fit, taken in that order,
/// and names the rest `too_large`: a login too big for what is left is
/// named, and a later, smaller one is still carried.
pub fn seal(
    answer: &Answer,
    id: &str,
    me: (DeviceId, &SigningKey),
    asker: &DeviceId,
    chain: &Chain,
) -> Result<Vec<u8>, Error> {
    let to = chain
        .devices()
        .iter()
        .find(|d| d.id() == *asker && d.kind == DeviceKind::Device && d.id() != me.0)
        .ok_or_else(|| {
            err("logins go only to another of your own machines on your verified device list")
        })?;
    let id = id.to_ascii_lowercase();
    if !id_fits(&id) {
        return Err(err("the command's id is not one a logins answer binds"));
    }
    let mut sorted: Vec<&Entry> = answer.entries.iter().collect();
    sorted.sort_by(|a, b| a.account().cmp(b.account()));
    if sorted.len() > usize::from(u16::MAX)
        || sorted.windows(2).any(|w| w[0].account() == w[1].account())
    {
        return Err(err("a logins answer names each account once"));
    }
    for e in &sorted {
        let fits = match e {
            Entry::Login { login, .. } => !login.is_empty() && u32::try_from(login.len()).is_ok(),
            Entry::NotShared { .. } => true,
        };
        if !account_fits(e.account()) || !fits {
            return Err(err(
                "a logins answer has an account name that is empty, too long, cannot be shown or cannot name an account, or an empty login",
            ));
        }
    }
    let room = MAX_SEALED - DEVICES_OVERHEAD - DEVICE_RECIPIENT - (2 + id.len() + 2);
    let carried = fit(&sorted, room)
        .ok_or_else(|| err("the accounts' names alone do not fit one logins answer"))?;
    e2e::seal_to_devices(
        LABEL_LOGINS_V1,
        LABEL_LOGINS_V1_KEY,
        &me.0,
        me.1,
        &[to.device],
        &body(&sorted, &id, &carried),
    )
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    if b.len() < n {
        return Err(refused());
    }
    let (head, rest) = b.split_at(n);
    *b = rest;
    Ok(head)
}

fn account(b: &mut &[u8]) -> Result<String, Error> {
    let n = usize::from(take(b, 1)?[0]);
    let s = std::str::from_utf8(take(b, n)?).map_err(|_| refused())?;
    if !account_fits(s) {
        return Err(refused());
    }
    Ok(s.to_string())
}

/// The answer the machine `asked` gave this machine, `me`, to the `logins`
/// command `id` it sent, opened and held to R-LOGIN-9: the signer is
/// `asked`, an active machine on `chain` (this machine's own verified
/// device list, never one the registry served unverified) and not this
/// machine; the record's one recipient is this machine; and the command id
/// its body binds is `id`. Anything else is refused, and a refusal does
/// not say which check failed.
pub fn open(
    sealed: &[u8],
    id: &str,
    me: &DeviceKey,
    asked: &DeviceId,
    chain: &Chain,
) -> Result<Answer, Error> {
    let mine = me.id();
    if sealed.len() > MAX_SEALED || sealed.len() < 4 + 16 || *asked == mine {
        return Err(refused());
    }
    let signer = chain
        .devices()
        .iter()
        .find(|d| d.id() == *asked && d.kind == DeviceKind::Device)
        .ok_or_else(refused)?;
    // Exactly one recipient, and it is this machine.
    if sealed[2..4] != [0, 1] || sealed[4..20] != mine.0 {
        return Err(refused());
    }
    let plain = Zeroizing::new(
        e2e::open_from_devices(
            sealed,
            LABEL_LOGINS_V1,
            LABEL_LOGINS_V1_KEY,
            asked,
            &signer.signing,
            me,
        )
        .map_err(|_| refused())?,
    );
    let mut b = &plain[..];
    if take(&mut b, 1)?[0] != BODY_V1 {
        return Err(refused());
    }
    let n = usize::from(take(&mut b, 1)?[0]);
    let bound = take(&mut b, n)?;
    let sent = id.to_ascii_lowercase();
    if !id_fits(&sent) || bound != sent.as_bytes() {
        return Err(refused());
    }
    let count = usize::from(u16::from_be_bytes(
        take(&mut b, 2)?.try_into().expect("2 bytes"),
    ));
    let mut entries: Vec<Entry> = Vec::new();
    for _ in 0..count {
        let tag = take(&mut b, 1)?[0];
        let name = account(&mut b)?;
        // In account-name order, each account once.
        if entries.last().is_some_and(|l| l.account() >= name.as_str()) {
            return Err(refused());
        }
        entries.push(match tag {
            ENTRY_LOGIN => {
                let kind = Kind::of(take(&mut b, 1)?[0]).ok_or_else(refused)?;
                let n = u32::from_be_bytes(take(&mut b, 4)?.try_into().expect("4 bytes")) as usize;
                if n == 0 {
                    return Err(refused());
                }
                Entry::Login {
                    account: name,
                    kind,
                    login: Login::new(take(&mut b, n)?.to_vec()),
                }
            }
            ENTRY_NOT_SHARED => Entry::NotShared {
                account: name,
                reason: Reason::of(take(&mut b, 1)?[0]).ok_or_else(refused)?,
            },
            _ => return Err(refused()),
        });
    }
    if !b.is_empty() {
        return Err(refused());
    }
    Ok(Answer { entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_is_the_documented_layout() {
        let entries = [
            Entry::Login {
                account: "claude:work".into(),
                kind: Kind::Claude,
                login: Login::new(b"placeholder-token-1".to_vec()),
            },
            Entry::NotShared {
                account: "codex".into(),
                reason: Reason::NotFile,
            },
            Entry::Login {
                account: "codex:team".into(),
                kind: Kind::Codex,
                login: Login::new(b"{}".to_vec()),
            },
        ];
        let sorted: Vec<&Entry> = entries.iter().collect();
        let all = [true, false, true];
        let got = body(&sorted, "ab", &all);
        let want = [
            &[1u8, 2][..],
            b"ab",
            &[0, 3],
            &[1, 11],
            b"claude:work",
            &[1, 0, 0, 0, 19],
            b"placeholder-token-1",
            &[2, 5],
            b"codex",
            &[2],
            &[1, 10],
            b"codex:team",
            &[2, 0, 0, 0, 2],
            b"{}",
        ]
        .concat();
        assert_eq!(&got[..], &want[..]);
        assert_eq!(got.len(), 2 + 2 + 2 + entries_len(&sorted, &all));
        // A login not carried is named and nothing more.
        let cut = body(&sorted, "ab", &[true, false, false]);
        assert_eq!(
            &cut[cut.len() - 13..],
            &[&[2u8, 10][..], b"codex:team", &[3]].concat()[..]
        );
        assert_eq!(
            cut.len(),
            2 + 2 + 2 + entries_len(&sorted, &[true, false, false])
        );
    }

    #[test]
    fn each_login_is_carried_when_it_still_fits_in_name_order() {
        let login = |account: &str, n: usize| Entry::Login {
            account: account.into(),
            kind: Kind::Codex,
            login: Login::new(vec![b'x'; n]),
        };
        let entries = [
            login("a", 100),
            Entry::NotShared {
                account: "b".into(),
                reason: Reason::NotFile,
            },
            login("c", 50),
            login("d", 10),
        ];
        let sorted: Vec<&Entry> = entries.iter().collect();
        let names: usize = sorted.iter().map(|e| named_len(e)).sum();
        assert_eq!(
            fit(&sorted, names + 104 + 54 + 14),
            Some(vec![true, false, true, true]),
            "all of them"
        );
        // One too big for the room is named, and the smaller ones after it are still carried.
        assert_eq!(
            fit(&sorted, names + 54 + 14),
            Some(vec![false, false, true, true])
        );
        assert_eq!(
            fit(&sorted, names + 104 + 13),
            Some(vec![true, false, false, false]),
            "one byte short of the last"
        );
        assert_eq!(
            fit(&sorted, names + 104 + 14),
            Some(vec![true, false, false, true])
        );
        assert_eq!(fit(&sorted, names), Some(vec![false; 4]));
        assert_eq!(fit(&sorted, names - 1), None, "the names alone do not fit");
        for room in [names, names + 14, names + 68, names + 172] {
            let carried = fit(&sorted, room).unwrap();
            assert!(entries_len(&sorted, &carried) <= room);
        }
    }

    #[test]
    fn a_login_prints_a_placeholder_and_never_its_bytes() {
        let l = Login::new(b"placeholder-token-1".to_vec());
        assert_eq!(format!("{l}"), PLACEHOLDER);
        assert_eq!(format!("{l:?}"), PLACEHOLDER);
        let e = Entry::Login {
            account: "claude:work".into(),
            kind: Kind::Claude,
            login: l,
        };
        let shown = format!("{:?}", Answer { entries: vec![e] });
        assert!(
            !shown.contains("placeholder-token") && shown.contains(PLACEHOLDER),
            "{shown}"
        );
    }

    #[test]
    fn every_reason_and_kind_reads_back_from_its_byte() {
        for r in Reason::ALL {
            assert_eq!(Reason::of(r.byte()), Some(r));
        }
        assert_eq!(
            Reason::ALL.map(Reason::code),
            ["not_shared", "not_file", "too_large", "unreadable"]
        );
        assert_eq!(
            (Kind::of(1), Kind::of(2), Kind::of(3), Reason::of(0)),
            (Some(Kind::Claude), Some(Kind::Codex), None, None)
        );
        assert_eq!(Reason::of(5), None);
    }
}
