//! Login copy (the login copy spec): one of the person's machines hands
//! its Claude Code and Codex logins to another of their machines.
//!
//! `gruntas providers share` makes a Claude Code account's login one that
//! can be handed over (`share`); `gruntas providers copy --from <machine>`
//! fetches every login this machine lacks from a holder (`copy`). The
//! format, its seal and the type every login byte is held in are
//! `gruntas_client::logins`; where a login is kept is the credentials
//! file's `logins` (`crate::oauth::Store`).
//!
//! This module is the contract between the two entry points and the CLI:
//! what each ended in, as types the CLI renders every line from, so the
//! entry points are filled without the CLI changing.

use crate::connect::ProviderAuth;
use crate::engine::EngineError;
use crate::instances::Registry;
use gruntas_client::logins::{Kind, Reason};
use std::path::PathBuf;

pub mod copy;
pub mod holder;
mod install;
pub mod share;

/// A Claude Code or Codex account here that runs on its vendor's own
/// login: no API key, stored or named. Accounts on a key are not copied
/// (the spec's non-goals).
#[derive(Clone)]
pub(crate) struct Account {
    pub name: String,
    pub kind: Kind,
    /// The directory its vendor keeps its login in, when there is a home
    /// to find it in.
    pub home: Option<PathBuf>,
    /// Whether its vendor's CLI was found.
    pub installed: bool,
    /// Whether config.json defines it, rather than it being one of the two
    /// every machine has (`claude`, `codex`).
    pub defined: bool,
}

/// Every account here that runs on its vendor's own login, by name.
pub(crate) fn accounts(provider: &ProviderAuth<'_>) -> Result<Vec<Account>, EngineError> {
    let reg = Registry::resolve(&provider.definitions()?, provider.env);
    Ok(reg
        .instances
        .values()
        .filter_map(|r| {
            let kind = match r.kind {
                "claude-code" => Kind::Claude,
                "codex-app-server" => Kind::Codex,
                _ => return None,
            };
            let b = r
                .backend
                .as_ref()
                .filter(|_| r.api_key_env.is_empty() && r.stored == crate::keys::Stored::No)?;
            Some(Account {
                name: r.name.clone(),
                kind,
                home: b.home.clone(),
                installed: b.path.is_some(),
                defined: reg.configured.contains(&r.name),
            })
        })
        .collect())
}

/// The readiness of the accounts `names`, in that order: asked of each
/// vendor all at once, each check bounded as `providers list --check`
/// bounds it.
pub(crate) fn reports(
    provider: &ProviderAuth<'_>,
    names: &[&str],
) -> Result<Vec<crate::readiness::Report>, EngineError> {
    use crate::readiness::{self, Probe};
    let reg = Registry::resolve(&provider.definitions()?, provider.env);
    let probe = Probe::at(
        readiness::neutral_dir(&provider.home()?)
            .map_err(|e| EngineError::new("data_dir_unwritable", e))?,
    );
    let resolved: Vec<_> = names.iter().filter_map(|n| reg.instances.get(*n)).collect();
    Ok(readiness::check_all(
        &resolved,
        &provider.credentials,
        &probe,
    ))
}

/// The ticket that builds an entry point, said until it has.
fn not_built(what: &str, ticket: &str) -> String {
    format!("{what} is not built yet ({ticket})")
}

/// A step of `share`, told as it happens: the vendor's own sign-in runs
/// between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareStep<'a> {
    /// Claude's sign-in is about to open a browser for `account`.
    SigningIn { account: &'a str },
    /// `account`'s login is kept, and can be handed to another machine.
    Shareable { account: &'a str },
}

/// Why `share` left an account as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareStopped {
    Cancelled,
    /// Claude Code is not installed for the account: its sign-in never ran.
    NotInstalled,
    /// Claude Code ended as done with no token heading on its screen, all
    /// of which was shown: a token it printed may have been too.
    MayBeShown,
    Failed,
}

/// What `share` ended in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shared {
    /// The accounts whose login this run made shareable.
    pub shareable: Vec<String>,
    /// The accounts it left as they were, each with why.
    pub not_shared: Vec<(String, ShareStopped)>,
    /// With no account named, every Claude Code account here already had
    /// a token, so none was asked.
    pub already_shareable: bool,
}

/// Why `share` did nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum ShareError {
    /// Nobody is at a terminal to approve Claude's sign-in (R-LOGIN-1).
    NoTerminal,
    /// Anything else, in its own words.
    Other(EngineError),
}

/// An account a copy installed here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedAccount {
    pub account: String,
    /// What to do when its readiness check says it cannot run here yet (a
    /// missing binary, say): the login is kept either way (R-LOGIN-10).
    pub fix: Option<String>,
}

/// Why a copy brought no login for an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotCopied {
    /// A Claude Code account with no shared login on the holder.
    NotShared,
    /// A Codex account whose login the holder does not keep in a file.
    NotFile,
    /// A login that did not fit the answer: the same command again fetches it.
    TooLarge,
    /// A Codex account whose login file the holder could not read.
    Unreadable,
    /// Its login came, and installing it here failed, with why: whatever
    /// the account wrote is removed (R-LOGIN-10).
    NotInstalled(String),
}

impl From<Reason> for NotCopied {
    fn from(r: Reason) -> NotCopied {
        match r {
            Reason::NotShared => NotCopied::NotShared,
            Reason::NotFile => NotCopied::NotFile,
            Reason::TooLarge => NotCopied::TooLarge,
            Reason::Unreadable => NotCopied::Unreadable,
        }
    }
}

/// What a copy ended in (R-LOGIN-10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    /// The accounts created, filled or refreshed here.
    pub copied: Vec<CopiedAccount>,
    /// The accounts signed in here by the vendor's own CLI, which the
    /// holder is told to leave out and a copy never touches (the Screens'
    /// "Kept (already signed in here)").
    pub kept: Vec<String>,
    /// The accounts no login was installed for, each with why.
    pub not_copied: Vec<(String, NotCopied)>,
}

/// Why a copy wrote nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum CopyError {
    /// The machine named is not one of the person's own machines (D1).
    NotYours,
    /// The machine named is this one.
    ThisMachine,
    /// No answer within `copy::WAIT` (R-LOGIN-5).
    Silent,
    /// A holder that refuses the command `unknown_command` (R-LOGIN-13):
    /// one older than login copy, or one of a release between LC02 and
    /// LC04, which knows the command and refuses it the same way
    /// (`copy::not_holding`).
    Outdated,
    /// The answer did not open as the holder's, for this machine and this
    /// command (R-LOGIN-9).
    BadAnswer,
    /// The holder has no account to hand over.
    NothingToShare,
    /// Another copy runs on this machine (R-LOGIN-5).
    Busy,
    /// The entry point is not built yet: LC04 builds it.
    NotBuilt,
    /// Anything else, in its own words.
    Other(EngineError),
}
