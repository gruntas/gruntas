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
//! one whose check does not answer is left as it is. One copy runs at a
//! time on a machine.

use super::install::{self, Install};
use super::{Account, Copied, CopiedAccount, CopyError, NotCopied};
use crate::connect::ProviderAuth;
use crate::engine::EngineError;
use crate::instances::Registry;
use crate::oauth::{LoginOrigin, Store};
use crate::readiness::{self, Probe, Readiness};
use gruntas_client::e2e::{unhex, DeviceId, DeviceKey};
use gruntas_client::host_command::{refusal, HostAnswer, HostCommand};
use gruntas_client::logins::{self, Entry};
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
    /// Its login is to be written: it is not signed in, or a copy
    /// installed it.
    Fill(Account),
    /// Left as it is, with why: its check did not answer.
    Untouched(String),
}

/// Fetches the holder's logins and installs those this machine lacks.
pub fn copy(asked: &Copy<'_>) -> Result<Copied, CopyError> {
    let p = asked.provider;
    let _one = one_at_a_time(p)?;
    let here = here(p).map_err(CopyError::Other)?;
    let have: Vec<String> = here.iter().filter(|(_, h)| matches!(h, Here::SignedIn)).map(|(n, _)| n.clone()).collect();
    let id = crate::sync::fleet::command_id();
    let a = asked.asker;
    let announced = crate::sync::god::Announced { api: &a.api, keys: &a.keys, chain: &a.chain, device: &a.device };
    let answer = crate::sync::god::ask_as(&announced, &asked.holder, asked.holder_name, &HostCommand::Logins { have: have.clone() }, &id, wait(p)).map_err(|(code, why)| match code.as_str() {
        "host_silent" => CopyError::Silent,
        "host_outdated" => CopyError::Outdated,
        "bad_answer" => CopyError::BadAnswer,
        _ => CopyError::Other(EngineError::new(&code, printable(&why))),
    })?;
    let sealed = match answer {
        HostAnswer::Logins { sealed } => sealed,
        HostAnswer::Refused { code, .. } if code == refusal::UNKNOWN_COMMAND => return Err(CopyError::Outdated),
        HostAnswer::Refused { code, message } => return Err(CopyError::Other(EngineError::new(&code, format!("{} refused: {}", printable(asked.holder_name), printable(&message))))),
        _ => return Err(CopyError::BadAnswer),
    };
    let sealed = unhex(&sealed).ok_or(CopyError::BadAnswer)?;
    let opened = logins::open(&sealed, &id, asked.key, &asked.holder, &a.chain).map_err(|_| CopyError::BadAnswer)?;
    let mut done = Copied { kept: have, ..Copied::default() };
    for entry in opened.entries {
        match entry {
            Entry::NotShared { account, reason } => done.not_copied.push((account, reason.into())),
            Entry::Login { account, kind, login } => {
                let how = match here.get(&account) {
                    None => Ok(Install::Create),
                    Some(Here::Fill(a)) if a.kind == kind => Ok(Install::Fill { home: a.home.clone() }),
                    Some(Here::Fill(_)) => Err(format!("it is not a {} account here", kind.name())),
                    // A holder that did not leave it out: kept all the same.
                    Some(Here::SignedIn) => continue,
                    Some(Here::Untouched(why)) => Err(why.clone()),
                };
                match how.and_then(|how| install::install(p, &account, kind, &login, &how)) {
                    Ok(()) => done.copied.push(CopiedAccount { account, fix: None }),
                    Err(why) => done.not_copied.push((account, NotCopied::NotInstalled(why))),
                }
            }
        }
    }
    // Each account installed, checked once: one that cannot run yet keeps
    // its login and says what it needs.
    let names: Vec<&str> = done.copied.iter().map(|c| c.account.as_str()).collect();
    let fixes: BTreeMap<String, Option<String>> = reports(p, &names).map_err(CopyError::Other)?.into_iter().map(|r| (r.instance, r.fix.filter(|_| !r.readiness.is_ready()))).collect();
    for c in &mut done.copied {
        c.fix = fixes.get(&c.account).cloned().flatten();
    }
    Ok(done)
}

/// What `CopyError::NotBuilt` says.
pub fn not_built() -> String {
    super::not_built("gruntas providers copy", "LC04")
}

/// The refusal, code and words, of a holder older than login copy, which
/// does not know a `logins` command (R-LOGIN-13): what a target says needs
/// updating.
pub fn not_holding() -> HostAnswer {
    HostAnswer::refused(refusal::UNKNOWN_COMMAND, "this machine does not know the command \"logins\". Upgrade gruntas on it")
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

/// The lock one copy holds while it runs: another is `Busy`.
fn one_at_a_time(p: &ProviderAuth<'_>) -> Result<std::fs::File, CopyError> {
    let dir = p.credentials.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let path = dir.join(LOCK);
    let failed = |e: std::io::Error| CopyError::Other(EngineError::new("copy_unlockable", format!("{} could not be locked: {e}", path.display())));
    gruntas_api::home::make(dir).map_err(|e| CopyError::Other(EngineError::new("data_dir_unwritable", e)))?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(failed)?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(CopyError::Busy),
        Err(std::fs::TryLockError::Error(e)) => Err(failed(e)),
    }
}

/// Every account here that runs on its vendor's login, and what a copy is
/// to do with it (D8): asked of the vendor, all at once, each check bounded
/// as `providers list --check` bounds it.
fn here(p: &ProviderAuth<'_>) -> Result<BTreeMap<String, Here>, EngineError> {
    let received: Vec<String> = Store::new(p.credentials.clone()).logins()?.into_iter().filter(|(_, k)| k.origin == LoginOrigin::Received).map(|(a, _)| a).collect();
    let accounts = super::accounts(p)?;
    let names: Vec<&str> = accounts.iter().map(|a| a.name.as_str()).collect();
    let reports = reports(p, &names)?;
    Ok(accounts
        .into_iter()
        .zip(reports)
        .map(|(a, r)| {
            let what = match r.readiness {
                // One a copy installed is refreshed, whatever its check says.
                _ if received.contains(&a.name) => Here::Fill(a.clone()),
                Readiness::Ready { .. } => Here::SignedIn,
                Readiness::Unknown { reason } => Here::Untouched(format!("its sign-in check here did not answer ({}), so it is left as it is", printable(&reason))),
                _ => Here::Fill(a.clone()),
            };
            (a.name, what)
        })
        .collect())
}

/// The readiness of the accounts `names`, in that order.
fn reports(p: &ProviderAuth<'_>, names: &[&str]) -> Result<Vec<readiness::Report>, EngineError> {
    let reg = Registry::resolve(&p.definitions()?, p.env);
    let probe = Probe::at(readiness::neutral_dir(&p.home()?).map_err(|e| EngineError::new("data_dir_unwritable", e))?);
    let resolved: Vec<_> = names.iter().filter_map(|n| reg.instances.get(*n)).collect();
    Ok(readiness::check_all(&resolved, &p.credentials, &probe))
}

/// Words from another machine or a vendor, with nothing that could move a
/// terminal's cursor.
fn printable(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}
