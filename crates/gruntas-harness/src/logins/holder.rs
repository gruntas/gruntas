//! The holder's side of a login copy (the login copy spec, R-LOGIN-6,
//! R-LOGIN-7): what this machine hands a machine that asked — each Claude
//! Code account's shared login from the credentials file's `logins`, and
//! each Codex account's login file, read here and nowhere else, only to
//! seal its bytes to the asking machine (`gruntas_client::logins::seal`).
//!
//! This is the one module that may read a Codex account's login file
//! (R-BACK-3 as the spec's D9 narrows it;
//! crates/gruntas/tests/codex_compliance.rs holds every other file to it).
//!
//! The holder asks nobody (D7): putting the asking machine on the person's
//! device list was their consent. It answers only an active machine on its
//! own verified list, other than itself, and takes that machine's key from
//! the list, never from the request (`seal`). A browser's command never
//! gets here (`host_command::open_command` refuses it `not_for_browser`),
//! and one that did would be refused the same.

use super::Account;
use crate::connect::ProviderAuth;
use crate::readiness::Readiness;
use crate::sync::announce::Announcer;
use gruntas_client::device_chain::Kind as DeviceKind;
use gruntas_client::e2e::{DeviceId, SigningKey, hex};
use gruntas_client::host_command::{HostAnswer, refusal};
use gruntas_client::logins::{self, Answer, Entry, Kind, Login, Reason};
use std::path::Path;

/// Codex's login file, in an account's Codex home.
const LOGIN_FILE: &str = "auth.json";

/// The answer to the `logins` command `id` from `from`, by the machine
/// `a` (its list brought up to date and verified against its pin by the
/// caller) whose signing key is `signing`. `have` names the accounts the
/// asker's own vendor CLI signed in, which are left out.
pub fn answer(
    provider: &ProviderAuth<'_>,
    a: &Announcer,
    signing: &SigningKey,
    id: &str,
    from: &DeviceId,
    have: &[String],
) -> HostAnswer {
    let sender = a.chain.devices().iter().find(|d| d.id() == *from);
    match sender.map(|d| d.kind) {
        Some(DeviceKind::Browser) => {
            return HostAnswer::refused(
                refusal::NOT_FOR_BROWSER,
                "logins go only to another of your own machines, never to a browser",
            );
        }
        Some(DeviceKind::Device) if *from != a.device => {}
        _ => {
            return HostAnswer::refused(
                "not_your_machine",
                "logins go only to another of your own machines on this machine's device list",
            );
        }
    }
    let found = match logins_here(provider, have) {
        Ok(f) => f,
        Err(e) => {
            return HostAnswer::refused(
                "host_failed",
                format!("this machine could not read its accounts: {}", e.message),
            );
        }
    };
    match logins::seal(&found, id, (a.device, signing), from, &a.chain) {
        Ok(sealed) => HostAnswer::Logins {
            sealed: hex(&sealed),
        },
        Err(e) => HostAnswer::refused("host_failed", e.0),
    }
}

/// `answer`, for the daemon whose gruntas home is `home`: its signing key
/// from its keystore, its accounts from its config and credentials file,
/// in the environment it runs in.
pub fn answer_here(
    home: &Path,
    a: &Announcer,
    id: &str,
    from: &DeviceId,
    have: &[String],
) -> HostAnswer {
    let signing = match gruntas_client::keystore::Keystore::new(home).signing_key() {
        Ok(s) => s,
        Err(e) => {
            return HostAnswer::refused(
                "host_failed",
                format!("this machine could not read its signing key: {e}"),
            );
        }
    };
    let env = gruntas_api::home::process_env;
    let provider = ProviderAuth {
        config: home.join(gruntas_api::home::CONFIG),
        credentials: home.join(gruntas_api::home::CREDENTIALS),
        env: &env,
    };
    answer(&provider, a, &signing, id, from, have)
}

/// Every account this machine can hand over, and each it can't with why,
/// less those named in `have` (R-LOGIN-7). An account the person never
/// defined here is one only when its vendor's CLI is installed: a machine
/// with no Codex has no Codex login to speak of.
///
/// A Codex account is asked of Codex first. One Codex says is not signed
/// in, or whose login expired, has no login to hand over and is left out;
/// one signed in with no login file keeps its login in the system
/// credential store (`not_file`). Its login file is read only when it is a
/// regular file no larger than an answer can carry: a link, a pipe or a
/// directory there is `not_file`, a larger file `too_large`, and a file
/// that could not be read `unreadable`.
fn logins_here(
    provider: &ProviderAuth<'_>,
    have: &[String],
) -> Result<Answer, crate::engine::EngineError> {
    let kept = crate::oauth::Store::new(provider.credentials.clone()).logins()?;
    let accounts: Vec<Account> = super::accounts(provider)?
        .into_iter()
        .filter(|a| !have.contains(&a.name) && (a.defined || a.installed))
        .collect();
    let codex: Vec<&str> = accounts
        .iter()
        .filter(|a| a.kind == Kind::Codex)
        .map(|a| a.name.as_str())
        .collect();
    let signed_out: Vec<String> = super::reports(provider, &codex)?
        .into_iter()
        .filter(|r| matches!(r.readiness, Readiness::NotSignedIn | Readiness::Expired))
        .map(|r| r.instance)
        .collect();
    let mut entries = Vec::new();
    for Account {
        name, kind, home, ..
    } in accounts
    {
        entries.push(match kind {
            Kind::Claude => match kept.get(&name) {
                Some(k) => Entry::Login {
                    login: Login::new(k.login.expose().to_vec()),
                    account: name,
                    kind,
                },
                None => Entry::NotShared {
                    account: name,
                    reason: Reason::NotShared,
                },
            },
            Kind::Codex if signed_out.contains(&name) => continue,
            Kind::Codex => match home.as_deref().map(|h| read_login(&h.join(LOGIN_FILE))) {
                Some(Ok(login)) => Entry::Login {
                    account: name,
                    kind,
                    login,
                },
                Some(Err(reason)) => Entry::NotShared {
                    account: name,
                    reason,
                },
                None => Entry::NotShared {
                    account: name,
                    reason: Reason::NotFile,
                },
            },
        });
    }
    Ok(Answer { entries })
}

/// A Codex login file's bytes, read only when `path` is a regular file of
/// its own (no link is followed, no pipe waited on) no larger than an
/// answer carries, into a buffer of its size that is wiped when dropped.
fn read_login(path: &Path) -> Result<Login, Reason> {
    use std::io::Read as _;
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Reason::NotFile),
        Err(_) => return Err(Reason::Unreadable),
    };
    if !meta.file_type().is_file() {
        return Err(Reason::NotFile);
    }
    let len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    if len > logins::MAX_SEALED {
        return Err(Reason::TooLarge);
    }
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let f = o.open(path).map_err(|_| Reason::Unreadable)?;
    // What was opened is what was looked at: a pipe or a device put at the
    // path between the two is refused, not read.
    if !f
        .metadata()
        .map_err(|_| Reason::Unreadable)?
        .file_type()
        .is_file()
    {
        return Err(Reason::NotFile);
    }
    // A link put at the path since it was looked at is refused, not
    // followed, and a pipe is never waited on.
    // Sized as it was, and one byte more to see a file that grew since:
    // read in place, never grown, so no copy of a byte is left unwiped.
    let mut buf = vec![0u8; len + 1];
    let mut got = 0;
    let read = loop {
        match (&f).read(&mut buf[got..]) {
            Ok(0) => break Ok(()),
            Ok(n) if got + n < buf.len() => got += n,
            Ok(_) => break Err(Reason::TooLarge),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break Err(Reason::Unreadable),
        }
    };
    match read {
        Ok(()) if got > 0 => {
            buf.truncate(got);
            Ok(Login::new(buf))
        }
        done => {
            buf.fill(0);
            Err(done.err().unwrap_or(Reason::NotFile))
        }
    }
}
