//! `gruntas providers copy --from <machine>`'s entry point (the login copy
//! spec, D7, D8, R-LOGIN-5, R-LOGIN-9, R-LOGIN-10): the target sends the
//! holder a `logins` host command naming the accounts its vendor's own CLI
//! signed in here, waits up to `WAIT` for the answer, opens it
//! (`gruntas_client::logins::open`) and installs what it lacks
//! (`super::install`), then checks each account it installed once.
//!
//! What a copy does to each account is D8's: one this machine lacks is
//! made; one whose readiness check says it is not signed in is filled; one
//! an earlier copy installed (its `logins` entry received) is refreshed, so
//! a re-shared token reaches it; one the vendor CLI signed in is kept, and
//! one whose check does not answer, or whose vendor CLI is not found here,
//! is left as it is. One copy runs at a time on a machine.
//!
//! A Codex login a copy wrote is not marked: once Codex says it is signed
//! in, it is the vendor's to a later copy, and is never refreshed by one
//! (docs/security/crypto.md, Login copy).

use super::install::{self, Install};
use super::{Account, Copied, CopiedAccount, CopyError, NotCopied};
use crate::connect::ProviderAuth;
use crate::engine::EngineError;
use crate::oauth::{LoginOrigin, Store};
use crate::readiness::{self, Readiness};
use gruntas_client::e2e::{DeviceId, DeviceKey, unhex};
use gruntas_client::host_command::{HostAnswer, HostCommand, refusal};
use gruntas_client::logins::{self, Entry, Kind};
use std::collections::BTreeMap;
use std::time::Duration;

/// How long the target waits for the holder's answer (R-LOGIN-5): one that
/// comes later is dropped, with nothing written.
pub const WAIT: Duration = Duration::from_secs(60);

/// The variable a debug build's test names a shorter wait with, in seconds.
pub const TEST_WAIT: &str = "GRUNTAS_TEST_COPY_WAIT";

/// The lock file, beside the credentials file, that one copy holds while
/// it runs.
const LOCK: &str = "logins-copy.lock";

/// Beside the lock: the holder whose last answer named logins too large
/// for it, so the next copy from it leaves out what a copy installed.
const REST: &str = "logins-copy.rest";

/// What `copy` is asked. The holder is resolved already: one of the
/// person's own machines on this machine's verified device list, and not
/// this machine.
pub struct Copy<'a> {
    /// This device's keys, list and signed registry client.
    pub asker: &'a crate::sync::announce::Announcer,
    /// This device's key, which the holder's answer is sealed to.
    pub key: &'a DeviceKey,
    /// The holder, and its name as the person's machines are shown.
    pub holder: DeviceId,
    pub holder_name: &'a str,
    /// config.json, the credentials file and the environment.
    pub provider: &'a ProviderAuth<'a>,
}

/// What an account here is to a copy (D8).
enum Here {
    /// The vendor's own CLI signed it in: kept, and named to the holder so
    /// it leaves it out.
    SignedIn,
    /// Its login is to be written: its check says it is not signed in, or
    /// its login expired (`signed_out`), or a copy installed it.
    Fill { account: Account, signed_out: bool },
    /// One a copy installed, left out of this request: the last copy from
    /// this holder named logins still to come (`REST`), and the holder
    /// sends again whatever it is not told to leave out.
    Received,
    /// Left as it is, with why: its check did not answer, or its vendor's
    /// CLI was not found here.
    Untouched(String),
}

/// Fetches the holder's logins and installs those this machine lacks.
pub fn copy(asked: &Copy<'_>) -> Result<Copied, CopyError> {
    let p = asked.provider;
    let _one = one_at_a_time(p)?;
    let rest = lock_dir(p).join(REST);
    // After an answer too large for one record, the next copy from the same
    // holder leaves out what an earlier copy installed, so the logins still
    // to come fit (R-LOGIN-8).
    let more_to_come =
        std::fs::read_to_string(&rest).is_ok_and(|s| s.trim() == asked.holder.to_string());
    let here = here(p, more_to_come).map_err(CopyError::Other)?;
    let have: Vec<String> = here
        .iter()
        .filter(|(_, h)| matches!(h, Here::SignedIn | Here::Received))
        .map(|(n, _)| n.clone())
        .collect();
    let id = crate::sync::fleet::command_id();
    let a = asked.asker;
    let announced = crate::sync::god::Announced {
        api: &a.api,
        keys: &a.keys,
        chain: &a.chain,
        device: &a.device,
    };
    // The Screens' "Kept (already signed in here)": the accounts signed in
    // here by the vendor's own CLI, which the holder is told to leave out.
    let signed_in: Vec<String> = here
        .iter()
        .filter(|(_, h)| matches!(h, Here::SignedIn))
        .map(|(n, _)| n.clone())
        .collect();
    let answer = crate::sync::god::ask_as(
        &announced,
        &asked.holder,
        asked.holder_name,
        &HostCommand::Logins { have },
        &id,
        wait(p),
    )
    .map_err(|(code, why)| match code.as_str() {
        "host_silent" => CopyError::Silent,
        "host_outdated" => CopyError::Outdated,
        "bad_answer" => CopyError::BadAnswer,
        _ => CopyError::Other(EngineError::new(&code, printable(&why))),
    })?;
    let sealed = match answer {
        HostAnswer::Logins { sealed } => sealed,
        HostAnswer::Refused { code, .. } if code == refusal::UNKNOWN_COMMAND => {
            return Err(CopyError::Outdated);
        }
        HostAnswer::Refused { code, message } => {
            return Err(CopyError::Other(EngineError::new(
                &code,
                format!(
                    "{} refused: {}",
                    printable(asked.holder_name),
                    printable(&message)
                ),
            )));
        }
        _ => return Err(CopyError::BadAnswer),
    };
    let sealed = unhex(&sealed).ok_or(CopyError::BadAnswer)?;
    let opened = logins::open(&sealed, &id, asked.key, &asked.holder, &a.chain)
        .map_err(|_| CopyError::BadAnswer)?;
    let mut done = Copied {
        kept: signed_in,
        ..Copied::default()
    };
    let mut kinds = BTreeMap::new();
    for entry in opened.entries {
        match entry {
            Entry::NotShared { account, reason } => done.not_copied.push((account, reason.into())),
            Entry::Login {
                account,
                kind,
                login,
            } => {
                let how = match here.get(&account) {
                    None => Ok(Install::Create),
                    Some(Here::Fill {
                        account: a,
                        signed_out,
                    }) if a.kind == kind => Ok(Install::Fill {
                        home: a.home.clone(),
                        signed_out: *signed_out,
                    }),
                    Some(Here::Fill { .. }) => {
                        Err(format!("it is not a {} account here", kind.name()))
                    }
                    // A holder that did not leave it out: kept all the same
                    // (already named in kept).
                    Some(Here::SignedIn) => continue,
                    // Left out of this request, sent all the same: as it is.
                    Some(Here::Received) => continue,
                    Some(Here::Untouched(why)) => Err(why.clone()),
                };
                match how.and_then(|how| install::install(p, &account, kind, &login, &how)) {
                    Ok(()) => {
                        kinds.insert(account.clone(), kind);
                        done.copied.push(CopiedAccount { account, fix: None });
                    }
                    Err(why) => done
                        .not_copied
                        .push((account, NotCopied::NotInstalled(why))),
                }
            }
        }
    }
    // Logins still to come from this holder: the next copy from it leaves
    // out the Claude accounts copies installed, which it would otherwise
    // refresh, and so be sent again ahead of the rest (a Codex one is left
    // out by its own sign-in, `here`). So the mark is kept only while it
    // helps: when this copy installed a Claude login. Kept for anything
    // else, a login that can never fit one answer, or a Codex account
    // filled again on every copy because it never reads as signed in, would
    // hold it for good, and a re-shared token would never reach the Claude
    // accounts it leaves out (D8).
    let claude_installed = kinds.values().any(|k| *k == Kind::Claude);
    if claude_installed
        && done
            .not_copied
            .iter()
            .any(|(_, why)| *why == NotCopied::TooLarge)
    {
        let _ = std::fs::write(&rest, asked.holder.to_string());
    } else {
        let _ = std::fs::remove_file(&rest);
    }
    // Each account installed, checked once: one that cannot run yet keeps
    // its login and says what it needs. A check that fails says nothing:
    // the logins are written, and the summary says so all the same.
    let names: Vec<&str> = done.copied.iter().map(|c| c.account.as_str()).collect();
    let Ok(reports) = super::reports(p, &names) else {
        return Ok(done);
    };
    let fixes: BTreeMap<String, Option<String>> = reports
        .into_iter()
        .map(|r| {
            (
                r.instance.clone(),
                fix_for(&r, kinds.get(&r.instance).copied(), asked.holder_name),
            )
        })
        .collect();
    for c in &mut done.copied {
        c.fix = fixes.get(&c.account).cloned().flatten();
    }
    Ok(done)
}

/// What a copied account's summary says it needs, from its check. A
/// Claude Code account a copy installed runs on the token it received, so
/// a check that says it is not signed in means Claude refused that token:
/// the fix is a new one from `holder`, never Claude's own login here,
/// which would put a vendor login in place of the copy. A missing binary,
/// say, is told as its check says.
fn fix_for(r: &readiness::Report, kind: Option<Kind>, holder: &str) -> Option<String> {
    match r.readiness {
        Readiness::Ready { .. } => None,
        Readiness::NotSignedIn | Readiness::Expired if kind == Some(Kind::Claude) => Some(
            readiness::copied_token_refused(&r.instance, Some(&printable(holder))),
        ),
        _ => r.fix.clone(),
    }
}

/// What `CopyError::NotBuilt` says.
pub fn not_built() -> String {
    super::not_built("gruntas providers copy", "LC04")
}

/// The refusal, code and words, of a holder older than login copy, which
/// does not know a `logins` command (R-LOGIN-13): what a target says needs
/// updating.
pub fn not_holding() -> HostAnswer {
    HostAnswer::refused(
        refusal::UNKNOWN_COMMAND,
        "this machine does not know the command \"logins\". Upgrade gruntas on it",
    )
}

/// How long this copy waits: `WAIT`, or in a debug build what a test names.
fn wait(p: &ProviderAuth<'_>) -> Duration {
    #[cfg(debug_assertions)]
    if let Ok(s) = (p.env)(TEST_WAIT).trim().parse::<u64>() {
        return Duration::from_secs(s);
    }
    let _ = p;
    WAIT
}

/// Where the lock and `REST` are: beside the credentials file.
fn lock_dir(p: &ProviderAuth<'_>) -> std::path::PathBuf {
    p.credentials
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf()
}

/// The lock one copy holds while it runs: another is `Busy`.
fn one_at_a_time(p: &ProviderAuth<'_>) -> Result<std::fs::File, CopyError> {
    let dir = lock_dir(p);
    let path = dir.join(LOCK);
    let failed = |e: std::io::Error| {
        CopyError::Other(EngineError::new(
            "copy_unlockable",
            format!("{} could not be locked: {e}", path.display()),
        ))
    };
    gruntas_api::home::make(&dir)
        .map_err(|e| CopyError::Other(EngineError::new("data_dir_unwritable", e)))?;
    let mut o = std::fs::OpenOptions::new();
    o.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(&path).map_err(failed)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(CopyError::Busy),
        Err(std::fs::TryLockError::Error(e)) => Err(failed(e)),
    }
}

/// Every account here that runs on its vendor's login, and what a copy is
/// to do with it (D8): asked of the vendor, all at once, each check bounded
/// as `providers list --check` bounds it. With `more_to_come`, one a copy
/// installed is left out of the request rather than refreshed.
fn here(p: &ProviderAuth<'_>, more_to_come: bool) -> Result<BTreeMap<String, Here>, EngineError> {
    let received: Vec<String> = Store::new(p.credentials.clone())
        .logins()?
        .into_iter()
        .filter(|(_, k)| k.origin == LoginOrigin::Received)
        .map(|(a, _)| a)
        .collect();
    let accounts = super::accounts(p)?;
    let names: Vec<&str> = accounts.iter().map(|a| a.name.as_str()).collect();
    let reports = super::reports(p, &names)?;
    Ok(accounts
        .into_iter()
        .zip(reports)
        .map(|(a, r)| {
            let signed_out = matches!(r.readiness, Readiness::NotSignedIn | Readiness::Expired);
            let what = match r.readiness {
                _ if received.contains(&a.name) && more_to_come => Here::Received,
                // One a copy installed is refreshed, whatever its check
                // says (D8), so a re-shared token reaches it. Only the
                // token changes, and it is replaced even if the person has
                // since signed the account in with Claude's own login: that
                // login is kept by Claude Code, not in `logins`, and is
                // left as it is.
                _ if received.contains(&a.name) => Here::Fill {
                    account: a.clone(),
                    signed_out,
                },
                Readiness::Ready { .. } => Here::SignedIn,
                Readiness::NotSignedIn | Readiness::Expired => Here::Fill {
                    account: a.clone(),
                    signed_out,
                },
                Readiness::NotInstalled => Here::Untouched(
                    "its vendor CLI wasn't found here, so it is left as it is".into(),
                ),
                Readiness::Unknown { reason } => Here::Untouched(format!(
                    "its sign-in check here did not answer ({}), so it is left as it is",
                    printable(&reason)
                )),
                // An account on an API key is not one a copy installs.
                Readiness::KeyNotSet { .. } => {
                    Here::Untouched("it runs on an API key here, so it is left as it is".into())
                }
            };
            (a.name, what)
        })
        .collect())
}

/// Words from another machine or a vendor, with nothing that could move a
/// terminal's cursor.
fn printable(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
