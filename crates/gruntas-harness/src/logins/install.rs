//! The target's side of a login copy (the login copy spec, D8,
//! R-LOGIN-10): each login received installed whole or not at all — a
//! Claude Code login into the credentials file's `logins`, marked
//! received; a Codex login written as the account's login file, 0600,
//! replaced by rename. A new account is made as `providers add` makes one:
//! a directory of its own under gruntas's `accounts`, and a definition
//! with nothing else in it, added only once its login is written.
//!
//! This is the one module that may write a Codex account's login file
//! (R-BACK-3 as the spec's D9 narrows it;
//! crates/gruntas/tests/codex_compliance.rs holds every other file to it).
//!
//! Every name is held to the one `providers add` would give an account of
//! its kind (`connect::new_instance`) before anything is made: the holder's
//! word for its own account is no reason to make a directory here.

use crate::connect::{new_instance, private_dir, ProviderAuth};
use crate::instances::{InstanceKind, Registry};
use crate::oauth::{LoginOrigin, Store};
use gruntas_client::logins::{Kind, Login};
use std::path::{Path, PathBuf};

/// Codex's login file, in an account's Codex home.
const LOGIN_FILE: &str = "auth.json";

/// What a copy does to an account it was handed a login for (D8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Install {
    /// This machine has no account by that name: made, as `providers add`
    /// makes one.
    Create,
    /// One that is not signed in, or that an earlier copy installed: its
    /// login written, its definition as it is. `home` is where its vendor
    /// keeps its login.
    Fill { home: Option<PathBuf> },
}

/// Whether `account` is a name `providers add` gives an account of `kind`:
/// the vendor's own (`claude`, `codex`) or `<vendor>:<name>`, with a name
/// after the colon and no colon in it.
pub(crate) fn name_fits(account: &str, kind: Kind) -> bool {
    let provider = kind.name();
    account == provider || new_instance(provider, account).is_ok_and(|whole| whole == account)
}

/// Installs `login` as `account`'s, an account of `kind`, as `how` says.
/// Whole or not at all: whatever it wrote is removed when a later step
/// fails. The error is why, in words that never hold the login.
pub(crate) fn install(provider: &ProviderAuth<'_>, account: &str, kind: Kind, login: &Login, how: &Install) -> Result<(), String> {
    if !name_fits(account, kind) {
        return Err(format!("its name is not one a {} account takes here", kind.name()));
    }
    let done = match how {
        Install::Create => create(provider, account, kind, login),
        Install::Fill { home } => write_login(provider, account, kind, login, home.as_deref()),
    };
    crate::readiness::forget(account);
    done
}

/// A new account: its directory, its login, then its definition.
fn create(provider: &ProviderAuth<'_>, account: &str, kind: Kind, login: &Login) -> Result<(), String> {
    let known = Registry::resolve(&provider.definitions().map_err(|e| e.message)?, provider.env);
    // As `providers add` refuses them: a name another account has in
    // another case (one directory on a disk that ignores case), or one an
    // account was renamed from (its sessions lead there).
    if let Some(other) = known.instances.keys().find(|k| k.eq_ignore_ascii_case(account)) {
        return Err(format!("{other} is here already"));
    }
    if let Some(other) = known.renamed.get(account) {
        return Err(format!("an account here was renamed from it, to {other}"));
    }
    let home = provider.home().map_err(|e| e.message)?;
    let dir = home.join(gruntas_api::home::ACCOUNTS).join(account.replace(':', "-"));
    if known.instances.values().any(|r| r.backend.as_ref().and_then(|b| b.home.as_deref()) == Some(dir.as_path())) {
        return Err("another account here keeps its login in the directory it would have".into());
    }
    let made = !dir.exists();
    let undo = |kept: bool| {
        if kept {
            let _ = Store::new(provider.credentials.clone()).remove_login(account);
        }
        if made {
            let _ = std::fs::remove_dir_all(&dir);
        } else if kind == Kind::Codex {
            let _ = std::fs::remove_file(dir.join(LOGIN_FILE));
        }
    };
    private_dir(&dir).map_err(|e| {
        undo(false);
        format!("its directory could not be made: {e}")
    })?;
    if let Err(why) = write_login(provider, account, kind, login, Some(&dir)) {
        undo(false);
        return Err(why);
    }
    let path = Some(dir.display().to_string());
    let definition = match kind {
        Kind::Claude => InstanceKind::ClaudeCode { binary: None, config_dir: path, env: Default::default(), args: Vec::new(), api_key_env: None, effort: None },
        Kind::Codex => InstanceKind::CodexAppServer { binary: None, codex_home: path, env: Default::default(), args: Vec::new(), api_key_env: None, effort: None },
    };
    provider.write(account, Some(&definition)).map_err(|e| {
        undo(kind == Kind::Claude);
        format!("its definition could not be written: {}", e.message)
    })
}

/// The login itself: a Claude Code one in `logins`, marked received; a
/// Codex one as the login file in `home`.
fn write_login(provider: &ProviderAuth<'_>, account: &str, kind: Kind, login: &Login, home: Option<&Path>) -> Result<(), String> {
    match kind {
        Kind::Claude => Store::new(provider.credentials.clone()).save_login(account, login, LoginOrigin::Received).map_err(|e| format!("its login could not be kept: {}", e.message)),
        Kind::Codex => {
            let home = home.ok_or("it has no directory to keep its login in")?;
            write_file(home, login).map_err(|e| format!("its login could not be written: {e}"))
        }
    }
}

/// `login` as `dir`'s login file, 0600 from the moment it exists, replacing
/// the one there by rename: a reader never sees half of it.
fn write_file(dir: &Path, login: &Login) -> std::io::Result<()> {
    use std::io::Write as _;
    if !dir.is_dir() {
        private_dir(dir)?;
    }
    let tmp = dir.join(format!(".{LOGIN_FILE}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let written = (|| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut f = o.open(&tmp)?;
        f.write_all(login.expose())?;
        f.sync_all()?;
        std::fs::rename(&tmp, dir.join(LOGIN_FILE))
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Carried from LC02's review: an answer's name is held to the one
    /// `providers add` gives an account of that kind, whatever the answer
    /// format takes.
    #[test]
    fn lc04_a_name_is_one_providers_add_gives_an_account_of_its_kind() {
        for (name, kind) in [("claude", Kind::Claude), ("claude:work", Kind::Claude), ("codex", Kind::Codex), ("codex:team-2", Kind::Codex)] {
            assert!(name_fits(name, kind), "{name}");
        }
        for (name, kind) in [("claude:", Kind::Claude), ("claude:a:b", Kind::Claude), ("codex:work", Kind::Claude), ("claude:work", Kind::Codex), ("codex", Kind::Claude), ("work", Kind::Claude), ("claude:a b", Kind::Claude), ("claude:../x", Kind::Claude)] {
            assert!(!name_fits(name, kind), "{name} as {}", kind.name());
        }
    }
}
