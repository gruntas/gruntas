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

use crate::connect::{ProviderAuth, new_instance, private_dir};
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
    /// keeps its login. `signed_out` is whether its readiness check said
    /// it is not signed in, or its login expired: only then is a Codex
    /// login file already there replaced (D8).
    Fill {
        home: Option<PathBuf>,
        signed_out: bool,
    },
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
pub(crate) fn install(
    provider: &ProviderAuth<'_>,
    account: &str,
    kind: Kind,
    login: &Login,
    how: &Install,
) -> Result<(), String> {
    if !name_fits(account, kind) {
        return Err(format!(
            "its name is not one a {} account takes here",
            kind.name()
        ));
    }
    let done = match how {
        Install::Create => create(provider, account, kind, login),
        Install::Fill { home, signed_out } => {
            // A second guard on D8: a login file here that no check said is
            // signed out may be the vendor CLI's own, and is never replaced.
            if kind == Kind::Codex
                && !signed_out
                && home
                    .as_deref()
                    .is_some_and(|h| std::fs::symlink_metadata(h.join(LOGIN_FILE)).is_ok())
            {
                return Err("it has a login here already that its sign-in check did not say is signed out, so it is left as it is".into());
            }
            write_login(provider, account, kind, login, home.as_deref())
        }
    };
    crate::readiness::forget(account);
    done
}

/// A new account: its directory, its login, then its definition.
fn create(
    provider: &ProviderAuth<'_>,
    account: &str,
    kind: Kind,
    login: &Login,
) -> Result<(), String> {
    let known = Registry::resolve(
        &provider.definitions().map_err(|e| e.message)?,
        provider.env,
    );
    // As `providers add` refuses them: a name another account has in
    // another case (one directory on a disk that ignores case), or one an
    // account was renamed from (its sessions lead there).
    if let Some(other) = known
        .instances
        .keys()
        .find(|k| k.eq_ignore_ascii_case(account))
    {
        return Err(format!("{other} is here already"));
    }
    if let Some(other) = known.renamed.get(account) {
        return Err(format!("an account here was renamed from it, to {other}"));
    }
    let home = provider.home().map_err(|e| e.message)?;
    let dir = home
        .join(gruntas_api::home::ACCOUNTS)
        .join(account.replace(':', "-"));
    if known
        .instances
        .values()
        .any(|r| r.backend.as_ref().and_then(|b| b.home.as_deref()) == Some(dir.as_path()))
    {
        return Err("another account here keeps its login in the directory it would have".into());
    }
    // A directory already there is taken only when it is empty: one with
    // anything in it is not this copy's to write into, or to clean up.
    let made = match std::fs::read_dir(&dir).map(|mut entries| entries.next().is_none()) {
        Ok(false) => {
            return Err(format!(
                "{} is here already and is not empty, so it is left as it is",
                dir.display()
            ));
        }
        Ok(true) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => return Err(format!("its directory could not be read: {e}")),
    };
    // A login kept under this name before the copy (a stale one an
    // account no longer here left): put back as it was if this one fails.
    let store = Store::new(provider.credentials.clone());
    let earlier = if kind == Kind::Claude {
        store.logins().map_err(|e| e.message)?.remove(account)
    } else {
        None
    };
    let undo = |kept: bool| {
        if kept {
            let _ = match &earlier {
                Some(k) => store.save_login(account, &k.login, k.origin),
                None => store.remove_login(account).map(|_| ()),
            };
        }
        if made {
            let _ = std::fs::remove_dir_all(&dir);
        } else if kind == Kind::Codex {
            // The directory was empty: the login file in it is this copy's.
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
        Kind::Claude => InstanceKind::ClaudeCode {
            binary: None,
            config_dir: path,
            env: Default::default(),
            args: Vec::new(),
            api_key_env: None,
            effort: None,
        },
        Kind::Codex => InstanceKind::CodexAppServer {
            binary: None,
            codex_home: path,
            env: Default::default(),
            args: Vec::new(),
            api_key_env: None,
            effort: None,
        },
    };
    provider.write(account, Some(&definition)).map_err(|e| {
        undo(kind == Kind::Claude);
        format!("its definition could not be written: {}", e.message)
    })
}

/// The login itself: a Claude Code one in `logins`, marked received; a
/// Codex one as the login file in `home`.
fn write_login(
    provider: &ProviderAuth<'_>,
    account: &str,
    kind: Kind,
    login: &Login,
    home: Option<&Path>,
) -> Result<(), String> {
    match kind {
        Kind::Claude => Store::new(provider.credentials.clone())
            .save_login(account, login, LoginOrigin::Received)
            .map_err(|e| format!("its login could not be kept: {}", e.message)),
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
        std::fs::rename(&tmp, dir.join(LOGIN_FILE))?;
        // The rename itself, on disk. The login is in place either way, so
        // a directory that cannot be synced does not fail it.
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
        Ok(())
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
        for (name, kind) in [
            ("claude", Kind::Claude),
            ("claude:work", Kind::Claude),
            ("codex", Kind::Codex),
            ("codex:team-2", Kind::Codex),
        ] {
            assert!(name_fits(name, kind), "{name}");
        }
        for (name, kind) in [
            ("claude:", Kind::Claude),
            ("claude:a:b", Kind::Claude),
            ("codex:work", Kind::Claude),
            ("claude:work", Kind::Codex),
            ("codex", Kind::Claude),
            ("work", Kind::Claude),
            ("claude:a b", Kind::Claude),
            ("claude:../x", Kind::Claude),
        ] {
            assert!(!name_fits(name, kind), "{name} as {}", kind.name());
        }
    }

    /// A scratch gruntas home, HOME beside it.
    fn scratch(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "gruntas-lc04-install-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn env_at(root: &Path) -> impl Fn(&str) -> String + use<> {
        let root = root.to_path_buf();
        move |k: &str| match k {
            "GRUNTAS_HOME" => root.display().to_string(),
            "HOME" => root.join("home").display().to_string(),
            "PATH" => root.join("bin").display().to_string(),
            _ => String::new(),
        }
    }

    /// D8's second guard: a Codex login file no check said is signed out is
    /// never replaced by a fill; one that is, is.
    #[test]
    fn lc04_a_fill_replaces_a_codex_login_only_when_its_check_said_signed_out() {
        let root = scratch("guard");
        let env = env_at(&root);
        let p = ProviderAuth {
            config: root.join("config.json"),
            credentials: root.join("credentials.json"),
            env: &env,
        };
        let home = root.join("codex-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(LOGIN_FILE), "the vendor's own").unwrap();
        let login = Login::new(b"copied".to_vec());
        let refused = install(
            &p,
            "codex:work",
            Kind::Codex,
            &login,
            &Install::Fill {
                home: Some(home.clone()),
                signed_out: false,
            },
        );
        assert!(
            refused.as_ref().is_err_and(|e| e.contains("left as it is")),
            "{refused:?}"
        );
        assert_eq!(
            std::fs::read(home.join(LOGIN_FILE)).unwrap(),
            b"the vendor's own"
        );
        install(
            &p,
            "codex:work",
            Kind::Codex,
            &login,
            &Install::Fill {
                home: Some(home.clone()),
                signed_out: true,
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(home.join(LOGIN_FILE)).unwrap(), b"copied");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A new account's directory already there with anything in it is not
    /// written into: the account is refused by name, and what is there
    /// stays.
    #[test]
    fn lc04_create_refuses_a_directory_that_is_not_empty() {
        let root = scratch("not-empty");
        let env = env_at(&root);
        let p = ProviderAuth {
            config: root.join("config.json"),
            credentials: root.join("credentials.json"),
            env: &env,
        };
        let dir = root.join(gruntas_api::home::ACCOUNTS).join("codex-work");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LOGIN_FILE), "someone else's").unwrap();
        let refused = install(
            &p,
            "codex:work",
            Kind::Codex,
            &Login::new(b"copied".to_vec()),
            &Install::Create,
        );
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("is here already and is not empty")),
            "{refused:?}"
        );
        assert_eq!(
            std::fs::read(dir.join(LOGIN_FILE)).unwrap(),
            b"someone else's"
        );
        assert!(
            std::fs::read_to_string(root.join("config.json")).is_err(),
            "no definition"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A Claude account that fails to install puts back the login kept
    /// under its name before the copy, rather than dropping it.
    #[cfg(unix)]
    #[test]
    fn lc04_a_failed_create_puts_back_the_login_kept_before_it() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("restore");
        let env = env_at(&root);
        // config.json cannot be replaced: its directory is read-only.
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("config.json"), "{}").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(locked.join("probe"), "").is_ok() {
            // Root writes anywhere: nothing to fail here.
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let p = ProviderAuth {
            config: locked.join("config.json"),
            credentials: root.join("credentials.json"),
            env: &env,
        };
        let store = Store::new(p.credentials.clone());
        store
            .save_login(
                "claude:old",
                &Login::new(b"stale".to_vec()),
                LoginOrigin::Received,
            )
            .unwrap();
        let failed = install(
            &p,
            "claude:old",
            Kind::Claude,
            &Login::new(b"copied".to_vec()),
            &Install::Create,
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            failed
                .as_ref()
                .is_err_and(|e| e.starts_with("its definition could not be written")),
            "{failed:?}"
        );
        let kept = store.logins().unwrap();
        assert_eq!(
            (kept["claude:old"].login.expose(), kept["claude:old"].origin),
            (&b"stale"[..], LoginOrigin::Received)
        );
        assert!(
            !root
                .join(gruntas_api::home::ACCOUNTS)
                .join("claude-old")
                .exists()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
