//! `gruntas enrol --stdio` (hidden; D15, R-ONB-26): the new machine's side
//! of way A, which `gruntas machines add <host>` starts on it over ssh. The
//! enrolment's JSON lines go over stdin and stdout and nothing else is
//! written there; a failure is reported on stderr, which reaches the other
//! machine's terminal over ssh, so with no control characters (registry
//! text is in it). The run itself is
//! gruntas-client's `enrol::join`.

use super::Ctx;
use crate::output::problem::Problem;
use gruntas_api::creds::{self, Identity};
use gruntas_api::{Error, fail};
use gruntas_client::enrol;
use gruntas_client::pairing;
use std::io::Write;

pub(super) fn run(ctx: &mut Ctx) -> Result<(), Error> {
    if !ctx.f.stdio {
        return Err(Problem::new("bad_usage", "gruntas enrol is run by gruntas machines add <host> on the machine it adds, as gruntas enrol --stdio")
            .fix_elsewhere("Add this machine from another one", "gruntas machines add <host>")
            .into());
    }
    #[cfg(unix)]
    let began = jiff::Timestamp::now().as_millisecond();
    // `--force`: this machine's keys were a removed machine's (A said so,
    // R-ONB-27), so they and the sign-in they held are moved aside, kept,
    // and the enrolment starts over with new ones.
    if ctx.f.force {
        move_aside(ctx)?;
    }
    // A machine signed in already is a re-run's (R-ONB-27): the sign-in is
    // held to A's person, and kept; no second one is collected.
    let signed_in = (!creds::stored_workspaces().is_empty())
        .then(|| creds::read_token(ctx.io.env, ""))
        .filter(|t| !t.is_empty());
    let store = super::sync::keystore(ctx)?;
    let api = gruntas_api::base_url_for(ctx.f.dev, ctx.io.env);
    let keep = super::pairing::keep_carried(ctx);
    let side = enrol::JoinSide {
        api: &api,
        store: &store,
        name: super::pairing::clip(&super::sync::device_name(ctx), pairing::MAX_NAME),
        os: super::pairing::os_name().into(),
        version: super::VERSION,
        signed_in,
        keep_locks: &*keep,
    };
    let drop_signed_in =
        cfg!(debug_assertions) && ctx.env("GRUNTAS_TEST_ENROL_DROP") == "signed_in";
    let mut save = |granted: &gruntas_api::CliAuthorization| {
        // Again at the save: a sign-in made here while this run waited stays.
        if !creds::stored_workspaces().is_empty() {
            return Err(
                "this machine was signed in while it waited, so it is set up already".to_string(),
            );
        }
        let id = Identity {
            key_id: granted.key_id.clone(),
            workspace: granted.workspace.clone(),
            workspace_name: granted.workspace_name.clone(),
        };
        creds::save_credentials(&granted.token, &id)
            .map(|_| ())
            .map_err(|e| e.to_string())?;
        if drop_signed_in {
            return Err("dropped after the sign-in was kept (test)".to_string());
        }
        Ok(())
    };
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let mut out = DropAt {
        inner: stdout.lock(),
        at: dropped_at(ctx),
    };
    enrol::join(&side, &mut stdin.lock(), &mut out, &mut save).map_err(|e| {
        Error::from(
            Problem::new("enrol_failed", enrol::printable(&e.0)).fix_elsewhere(
                "To finish, on the other machine, run again",
                "gruntas machines add",
            ),
        )
    })?;
    // Then this machine's setup, its lines streamed back for A to print
    // under this machine's name (R-ONB-28). It is signed in now, so setup
    // asks for no sign-in; its server is started, unattended (D2), and
    // said before where it stands.
    let mut lines = super::setup::lines(ctx);
    #[cfg(unix)]
    let ready = {
        let from = enrol::repositories(&mut stdin.lock());
        let (_, mut server) = super::server_on::setup_lines(ctx, false)
            .expect("unattended, it asks nothing to cancel");
        let ready = super::ready::here(ctx, from, began);
        // How to start it is the adding machine's to say, run from there.
        if ready.reason == "not_running" {
            server.clear();
        }
        // "This machine is set up" is `ready`'s to say now (A15); a setup
        // still owing something keeps its line.
        let end = if super::setup::state(ctx) == super::setup::State::Ready {
            lines.len()
        } else {
            lines.len() - 1
        };
        lines.splice(lines.len() - 1..end, server);
        ready
    };
    for text in lines {
        let _ = out.write_all(enrol::Message::Event { text }.line().as_bytes());
    }
    // Whether it can take work, as that server sees it (A15).
    #[cfg(unix)]
    let _ = out.write_all(enrol::Message::Ready(ready).line().as_bytes());
    let _ = out.flush();
    Ok(())
}

/// The removed machine's keys and the sign-in they held, renamed in place
/// with a `.removed-<time>` suffix: kept, never deleted.
fn move_aside(ctx: &Ctx) -> Result<(), Error> {
    let home = gruntas_api::home::dir(ctx.io.env)?;
    let stamp = jiff::Timestamp::now().as_second();
    for name in [
        "device.json",
        "signing.json",
        "account-key.json",
        "user-keys.json",
        "device-list.json",
        "credentials.json",
    ] {
        let from = home.join(name);
        if from.exists() {
            std::fs::rename(&from, home.join(format!("{name}.removed-{stamp}"))).map_err(|e| {
                fail(
                    "enrol_failed",
                    format!("could not move {} aside: {e}", from.display()),
                )
            })?;
        }
    }
    Ok(())
}

/// A test's dropped channel (debug builds only): `GRUNTAS_TEST_ENROL_DROP`
/// names the message this machine fails to send, so a test can break way A
/// at each step and run it again (R-ONB-27).
fn dropped_at(ctx: &Ctx) -> String {
    let at = ctx.env("GRUNTAS_TEST_ENROL_DROP");
    if cfg!(debug_assertions) && !at.is_empty() {
        format!("\"t\":\"{at}\"")
    } else {
        String::new()
    }
}

struct DropAt<W> {
    inner: W,
    at: String,
}

impl<W: Write> Write for DropAt<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !self.at.is_empty() && String::from_utf8_lossy(buf).contains(&self.at) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "dropped (test)",
            ));
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
