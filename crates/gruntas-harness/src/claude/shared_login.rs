//! Claude Code launched on a shared login (the login copy spec, D3,
//! R-LOGIN-4): an account whose login another of the person's machines
//! handed this one is launched, checked for readiness and asked its auth
//! status with that login in Claude Code's own token variable; every other
//! Claude Code launch clears the variable, so one exported in a shell never
//! applies to an account.
//!
//! This is the one module of the Claude backend that may name that variable
//! (R-BACK-2 as the spec's D9 narrows it; crates/gruntas/tests/claude_compliance.rs
//! holds every other file to it). Two calls make it so: `attach`, as the
//! registry is resolved beside the stored keys, hands each received login
//! to its account's backend; `pass`, from `claude::environment`, which
//! every Claude Code process gruntas starts takes its environment from (a
//! session, an attended launch, `claude auth status` and so readiness, the
//! assistant's runs), sets the variable or clears it.
//!
//! A login this machine made (`gruntas providers share`) is only served to
//! the person's other machines: the account here runs on Claude Code's own
//! login, as it did before it was shared (D3).

use crate::instances::{Backend, Resolved};
use crate::oauth::{LoginOrigin, Store};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Claude Code's own token variable.
const VARIABLE: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// Hands each Claude Code account whose `logins` entry was received its
/// login. One on an API key has none: its key is what it runs on. A
/// credentials file that cannot be read hands none, and so every account
/// launches without one, as the stored keys' `keys::apply` leaves them.
pub(crate) fn attach(instances: &mut BTreeMap<String, Resolved>, credentials: &Path) {
    let Ok(kept) = Store::new(credentials.to_path_buf()).logins() else {
        return;
    };
    for (account, k) in kept
        .into_iter()
        .filter(|(_, k)| k.origin == LoginOrigin::Received)
    {
        let Some(r) = instances
            .get_mut(&account)
            .filter(|r| r.kind == "claude-code")
        else {
            continue;
        };
        if let Some(b) = r.backend.as_mut().filter(|b| b.key.is_none()) {
            b.shared_login = Some(Arc::new(k.login));
        }
    }
}

/// The variable cleared for a Claude Code process started with no
/// account's environment (`claude stop`, `claude plugin …`): one exported
/// in a shell never reaches it.
pub(crate) fn clear(c: &mut std::process::Command) {
    c.env_remove(VARIABLE);
}

/// The variable for one Claude Code process: set to the account's received
/// login, or cleared, whatever gruntas's environment or the account's own
/// `env` held. The login is set as a plain `String`, as a stored API key is
/// (`Backend.key`): the `Command` it is handed to keeps its own copy of the
/// environment, which nothing wipes. Nothing prints either: `launch::Plan`'s
/// debug form names the variables it sets and none of their values.
pub(crate) fn pass(b: &Backend, remove: &mut Vec<&'static str>, set: &mut Vec<(String, String)>) {
    set.retain(|(k, _)| k != VARIABLE);
    match b
        .shared_login
        .as_ref()
        .and_then(|l| std::str::from_utf8(l.expose()).ok())
    {
        Some(login) => set.push((VARIABLE.into(), login.into())),
        None => remove.push(VARIABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::logins::Login;

    fn backend(login: Option<&str>) -> Backend {
        let mut env = BTreeMap::new();
        env.insert(VARIABLE.to_string(), "from-config".to_string());
        Backend {
            binary: "claude".into(),
            path: None,
            config_dir: None,
            home: None,
            env,
            args: vec![],
            key: None,
            shared_home: None,
            shared_login: login.map(|l| Arc::new(Login::new(l.as_bytes().to_vec()))),
        }
    }

    #[test]
    fn r_login_4_a_received_login_is_set_and_every_other_launch_clears_the_variable() {
        let (remove, set) =
            crate::claude::environment(&backend(Some("placeholder-shared-login-0001")));
        assert!(!remove.contains(&VARIABLE));
        assert_eq!(
            set.iter()
                .filter(|(k, _)| k == VARIABLE)
                .map(|(_, v)| v.as_str())
                .collect::<Vec<_>>(),
            ["placeholder-shared-login-0001"]
        );
        let (remove, set) = crate::claude::environment(&backend(None));
        assert!(remove.contains(&VARIABLE), "cleared: {remove:?}");
        assert!(
            !set.iter().any(|(k, _)| k == VARIABLE),
            "not even the account's own env sets it"
        );
        assert!(
            !format!("{:?}", backend(Some("placeholder-shared-login-0001")))
                .contains("placeholder-shared-login"),
            "a backend's debug form holds no login"
        );
    }
}
