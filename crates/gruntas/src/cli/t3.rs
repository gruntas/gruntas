//! T3 Code on the person's accounts (`gruntas_harness::t3`), as setup and the
//! account commands run it.

use super::Ctx;
use gruntas_harness::instances::Registry;
use gruntas_harness::t3::{self, Act, Report};

/// None without T3 Code.
pub(super) fn sync(ctx: &Ctx, act: Act) -> Result<Option<Report>, String> {
    let load = || super::prompt::load_instances().map(|c| Registry::resolve(&c, ctx.io.env)).map_err(|e| e.to_string());
    t3::sync(ctx.io.env, &load, act)
}

/// Setup's line for how T3 Code stands: what is wrong, or how many accounts
/// run through gruntas (R-T3-13).
pub(super) fn line(synced: &Result<Report, String>) -> Result<String, String> {
    match synced {
        Ok(Report { unreadable: Some(file), .. }) => Err(format!("left alone, as {} isn't valid JSON", file.display())),
        Ok(r) => Ok(format!("runs through gruntas ({} account{})", r.accounts, if r.accounts == 1 { "" } else { "s" })),
        Err(e) => Err(format!("not connected: {e}")),
    }
}
