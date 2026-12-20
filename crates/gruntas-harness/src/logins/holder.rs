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
use crate::sync::announce::Announcer;
use gruntas_client::device_chain::Kind as DeviceKind;
use gruntas_client::e2e::{hex, DeviceId, SigningKey};
use gruntas_client::host_command::{refusal, HostAnswer};
use gruntas_client::logins::{self, Answer, Entry, Kind, Login, Reason};
use std::path::Path;

/// Codex's login file, in an account's Codex home.
const LOGIN_FILE: &str = "auth.json";

/// The answer to the `logins` command `id` from `from`, by the machine
/// `a` (its list brought up to date and verified against its pin by the
/// caller) whose signing key is `signing`. `have` names the accounts the
/// asker's own vendor CLI signed in, which are left out.
pub fn answer(provider: &ProviderAuth<'_>, a: &Announcer, signing: &SigningKey, id: &str, from: &DeviceId, have: &[String]) -> HostAnswer {
    let sender = a.chain.devices().iter().find(|d| d.id() == *from);
    match sender.map(|d| d.kind) {
        Some(DeviceKind::Browser) => return HostAnswer::refused(refusal::NOT_FOR_BROWSER, "logins go only to another of your own machines, never to a browser"),
        Some(DeviceKind::Device) if *from != a.device => {}
        _ => return HostAnswer::refused("not_your_machine", "logins go only to another of your own machines on this machine's device list"),
    }
    let found = match logins_here(provider, have) {
        Ok(f) => f,
        Err(e) => return HostAnswer::refused("host_failed", format!("this machine could not read its accounts: {}", e.message)),
    };
    match logins::seal(&found, id, (a.device, signing), from, &a.chain) {
        Ok(sealed) => HostAnswer::Logins { sealed: hex(&sealed) },
        Err(e) => HostAnswer::refused("host_failed", e.0),
    }
}

/// `answer`, for the daemon whose gruntas home is `home`: its signing key
/// from its keystore, its accounts from its config and credentials file,
/// in the environment it runs in.
pub fn answer_here(home: &Path, a: &Announcer, id: &str, from: &DeviceId, have: &[String]) -> HostAnswer {
    let signing = match gruntas_client::keystore::Keystore::new(home).signing_key() {
        Ok(s) => s,
        Err(e) => return HostAnswer::refused("host_failed", format!("this machine could not read its signing key: {e}")),
    };
    let env = gruntas_api::home::process_env;
    let provider = ProviderAuth { config: home.join(gruntas_api::home::CONFIG), credentials: home.join(gruntas_api::home::CREDENTIALS), env: &env };
    answer(&provider, a, &signing, id, from, have)
}

/// Every account this machine can hand over, and each it can't with why,
/// less those named in `have` (R-LOGIN-7). An account the person never
/// defined here is one only when its vendor's CLI is installed: a machine
/// with no Codex has no Codex login to speak of.
fn logins_here(provider: &ProviderAuth<'_>, have: &[String]) -> Result<Answer, crate::engine::EngineError> {
    let kept = crate::oauth::Store::new(provider.credentials.clone()).logins()?;
    let mut entries = Vec::new();
    for Account { name, kind, home, installed, defined } in super::accounts(provider)? {
        if have.contains(&name) || !(defined || installed) {
            continue;
        }
        entries.push(match kind {
            Kind::Claude => match kept.get(&name) {
                Some(k) => Entry::Login { login: Login::new(k.login.expose().to_vec()), account: name, kind },
                None => Entry::NotShared { account: name, reason: Reason::NotShared },
            },
            Kind::Codex => match home.map(|h| std::fs::read(h.join(LOGIN_FILE))) {
                Some(Ok(bytes)) if !bytes.is_empty() => Entry::Login { account: name, kind, login: Login::new(bytes) },
                _ => Entry::NotShared { account: name, reason: Reason::NotFile },
            },
        });
    }
    Ok(Answer { entries })
}
