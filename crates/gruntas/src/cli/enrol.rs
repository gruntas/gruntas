//! `gruntas enrol --stdio` (hidden; D15, R-ONB-26): the new machine's side
//! of way A, which `gruntas machines add <host>` starts on it over ssh. The
//! enrolment's JSON lines go over stdin and stdout and nothing else is
//! written there; a failure is reported on stderr, which reaches the other
//! machine's terminal over ssh, so with no control characters (registry
//! text is in it). The run itself is
//! gruntas-client's `enrol::join`.

use super::Ctx;
use gruntas_api::creds::{self, Identity};
use gruntas_api::{fail, Error};
use gruntas_client::enrol;
use gruntas_client::pairing;

pub(super) fn run(ctx: &mut Ctx) -> Result<(), Error> {
    if !ctx.f.stdio {
        return Err(fail("bad_usage", "`gruntas enrol` is run by `gruntas machines add <host>` on the machine it adds, as `gruntas enrol --stdio`"));
    }
    // A machine signed in already is set up already (OB12): saving the
    // sign-in this run collects would orphan the key it holds.
    if !creds::stored_workspaces().is_empty() {
        return Err(fail("enrol_failed", "this machine is signed in already — it is set up already"));
    }
    let store = super::sync::keystore(ctx)?;
    let api = gruntas_api::base_url_for(ctx.f.dev, ctx.io.env);
    let side = enrol::JoinSide {
        api: &api,
        store: &store,
        name: super::pairing::clip(&super::sync::device_name(ctx), pairing::MAX_NAME),
        os: super::pairing::os_name().into(),
        version: super::VERSION,
    };
    let mut save = |granted: &gruntas_api::CliAuthorization| {
        // Again at the save: a sign-in made here while this run waited stays.
        if !creds::stored_workspaces().is_empty() {
            return Err("this machine was signed in while it waited — it is set up already".to_string());
        }
        let id = Identity { key_id: granted.key_id.clone(), workspace: granted.workspace.clone(), workspace_name: granted.workspace_name.clone() };
        creds::save_credentials(&granted.token, &id).map(|_| ()).map_err(|e| e.to_string())
    };
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    enrol::join(&side, &mut stdin.lock(), &mut stdout.lock(), &mut save).map(|_| ()).map_err(|e| fail("enrol_failed", format!("{} — run `gruntas machines add` again on the other machine to finish", enrol::printable(&e.0))))
}
