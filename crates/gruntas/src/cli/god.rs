//! What gruntas-mcp's steering tools need of the command line beyond
//! `agents::ask_holder` (god agent D5): this machine's name, which a steer's
//! origin carries.

use super::sync::printable;
use super::synced::keys;

/// This machine's name as the person's machine names show it, with its
/// handle beside it (the machine names spec, R-NAME-4; the names kept
/// here, nothing read), else its name on the verified device list; none
/// without sync set up here (`ask_holder` then says how to set it up).
pub fn this_machine() -> Option<String> {
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let k = keys(ctx).ok()?;
        let me = k.device.to_string();
        let user = super::sync::keyed_client(ctx, "the god agent")
            .ok()
            .and_then(|c| c.user_id().ok());
        use gruntas_harness::sync::tailscale;
        let status = tailscale::status(&tailscale::socket(ctx.io.env))
            .ok()
            .filter(|s| s.running());
        let shown = gruntas_api::home::dir(ctx.io.env)
            .ok()
            .zip(user)
            .and_then(|(home, user)| {
                gruntas_harness::sync::machine_names::Named::kept(
                    &home,
                    &user,
                    &k.chain,
                    &me,
                    status.as_ref(),
                )
                .shown(&me)
            });
        shown
            .or_else(|| {
                k.chain
                    .devices()
                    .iter()
                    .find(|d| d.id() == k.device)
                    .map(|d| d.name.clone())
            })
            .map(|n| printable(&n))
    })
}

/// This machine's device id on the verified device list, read from its own
/// files: none without sync set up here.
pub fn this_device() -> Option<String> {
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        keys(ctx).ok().map(|k| k.device.to_string())
    })
}
