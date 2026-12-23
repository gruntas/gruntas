//! `gruntas providers share`'s entry point (the login copy spec, D3,
//! R-LOGIN-1, R-LOGIN-2): makes Claude Code accounts' logins ones that can
//! be handed to the person's other machines, and keeps each in the
//! credentials file's `logins`, marked made here.
//!
//! For each account: the guidance step, then Claude Code's own
//! `claude setup-token` with that account's config directory, in gruntas's
//! own directory (`claude::setup_token`, which keeps the token off the
//! person's screen), then the token kept. An account whose run fails, or
//! is cancelled, keeps whatever it had and is named in the summary. With
//! nobody at a terminal it fails at once, having changed nothing.

use super::{Account, ShareError, ShareStep, ShareStopped, Shared};
use crate::claude::setup_token::{self, Stopped};
use crate::connect::ProviderAuth;
use crate::engine::EngineError;
use crate::instances::Registry;
use crate::oauth::{LoginOrigin, Store};
use gruntas_client::logins::Kind;

/// What `share` is asked.
pub struct Share<'a> {
    /// The accounts named; none means every Claude Code account here whose
    /// login is not shared yet.
    pub accounts: &'a [String],
    /// config.json, the credentials file and the environment.
    pub provider: &'a ProviderAuth<'a>,
    /// Whether a person is at this terminal.
    pub interactive: bool,
}

/// Makes the accounts' logins shareable, telling `on` each step as it
/// happens.
pub fn share(asked: &Share<'_>, on: &mut dyn FnMut(ShareStep<'_>)) -> Result<Shared, ShareError> {
    if !asked.interactive {
        return Err(ShareError::NoTerminal);
    }
    let p = asked.provider;
    let store = Store::new(p.credentials.clone());
    let chosen = chosen(asked, &store).map_err(ShareError::Other)?;
    let mut done = Shared::default();
    if chosen.is_empty() {
        // With none named, every Claude Code account here had a token.
        done.already_shareable = asked.accounts.is_empty()
            && super::accounts(p)
                .map_err(ShareError::Other)?
                .iter()
                .any(|a| a.kind == Kind::Claude);
        return Ok(done);
    }
    let reg = Registry::resolve(&p.definitions().map_err(ShareError::Other)?, p.env);
    let dir = crate::readiness::neutral_dir(&p.home().map_err(ShareError::Other)?)
        .map_err(|e| ShareError::Other(EngineError::new("data_dir_unwritable", e)))?;
    for a in chosen {
        // A binary that is not here is not looked for on gruntas's own PATH,
        // and no browser is said to open.
        let Some(backend) = reg
            .instances
            .get(&a.name)
            .and_then(|r| r.backend.as_ref())
            .filter(|_| a.installed)
        else {
            done.not_shared.push((a.name, ShareStopped::NotInstalled));
            continue;
        };
        on(ShareStep::SigningIn { account: &a.name });
        match setup_token::run(backend, &dir) {
            Ok(login) => {
                // An account that runs on a token another machine handed it
                // has no Claude login of its own here: it runs on the new
                // token as it did on the old one.
                let origin = match store.login(&a.name).map_err(ShareError::Other)? {
                    Some(k) if k.origin == LoginOrigin::Received => LoginOrigin::Received,
                    _ => LoginOrigin::Made,
                };
                store
                    .save_login(&a.name, &login, origin)
                    .map_err(ShareError::Other)?;
                on(ShareStep::Shareable { account: &a.name });
                done.shareable.push(a.name);
            }
            Err(why) => done.not_shared.push((a.name, stopped(why))),
        }
    }
    Ok(done)
}

/// The accounts to share, in order: those named, each a Claude Code
/// account here on Claude's own login; or, with none named, every one
/// whose `logins` has no token for it. A name that is none of them fails
/// the whole run before anything is asked.
fn chosen(asked: &Share<'_>, store: &Store) -> Result<Vec<Account>, EngineError> {
    let claude: Vec<Account> = super::accounts(asked.provider)?
        .into_iter()
        .filter(|a| a.kind == Kind::Claude)
        .collect();
    if asked.accounts.is_empty() {
        let kept = store.logins()?;
        return Ok(claude
            .into_iter()
            .filter(|a| !kept.contains_key(&a.name))
            .collect());
    }
    let mut out: Vec<Account> = Vec::new();
    for name in asked.accounts {
        let Some(a) = claude.iter().find(|a| a.name == *name) else {
            return Err(EngineError::new(
                "no_instance",
                format!(
                    "{} is not a Claude Code account on Claude's own login here. gruntas providers list shows them",
                    name.escape_debug()
                ),
            ));
        };
        if !out.iter().any(|o| o.name == a.name) {
            out.push(a.clone());
        }
    }
    Ok(out)
}

/// Why the sign-in gave no token, as the summary names it.
fn stopped(why: Stopped) -> ShareStopped {
    match why {
        Stopped::Cancelled => ShareStopped::Cancelled,
        Stopped::NotInstalled => ShareStopped::NotInstalled,
        Stopped::MayBeShown => ShareStopped::MayBeShown,
        Stopped::Failed => ShareStopped::Failed,
    }
}
