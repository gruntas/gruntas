//! `gruntas devices`: the machines that sync this workspace's sessions, and
//! adding one (R-E2E-3; canon, engineering/crypto.md → Adding a device).
//!
//! - `list`: the devices on the person's device list, verified against the
//!   one this machine keeps, this one marked, and any revoked on the
//!   dashboard that the list still names.
//! - `add`: pairs a new machine by a short code (`pairing.rs`), the other
//!   end of its `gruntas sync join`.
//!
//! - `remove NAME`: takes a device off the person's device list and rotates
//!   the user key away from it (`remove`).
//!
//! All need a key to a paid workspace (R-SYNC-1).

use super::Ctx;
use super::sync::{keyed_client, printable};
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::device_chain::{Change, Device as ChainDevice, Kind, Subject};
use gruntas_client::e2e::DeviceId;
use serde_json::json;

pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    use super::chain::{self, Me, describe};
    let me = Me::load(ctx)?;
    let client = keyed_client(ctx, "gruntas machines")?;
    let v = chain::verified(ctx, &client, &me)?;
    let listed = chain::listed_devices(ctx, &client);
    let revoked = chain::revoked_on_dashboard(&v.chain, &listed);
    let rows: Vec<_> = v
        .chain
        .devices()
        .iter()
        .map(|d| json!({ "id": d.id().to_string(), "kind": chain::kind_label(d.kind), "name": printable(&d.name), "os": printable(&d.os), "this_device": d.id() == me.device.id(), "revoked": revoked.iter().any(|r| r.id() == d.id()) }))
        .collect();
    let lines: Vec<String> = v
        .chain
        .devices()
        .iter()
        .map(|d| {
            let this = if d.id() == me.device.id() {
                "  (this device)"
            } else {
                ""
            };
            let gone = if revoked.iter().any(|r| r.id() == d.id()) {
                "  (revoked on the dashboard, and gruntas machines remove finishes it)"
            } else {
                ""
            };
            format!("{}{this}{gone}", describe(d, &v.entries))
        })
        .collect();
    let summary = format!(
        "{}\n{} on your device list, user key generation {}",
        lines.join("\n"),
        rows.len(),
        v.chain.generation()
    );
    chain::say(
        ctx,
        json!({ "devices": rows, "generation": v.chain.generation() }),
        summary,
    )
}

/// `gruntas machines remove NAME` (canon, engineering/devices.md → Removing a
/// device): the device is taken off the person's list and the user key
/// rotated away from it, in one post. Before anything is asked of the
/// person, the prompt names every device the new key goes to; then the
/// removal entry signed by this device, generation g+1
/// wrapped to every device left and the kit, and g wrapped under g+1. The
/// other devices take the new generation at their next sync, verifying it
/// against their pins.
///
/// A device revoked on the dashboard is refused by the registry already,
/// but only a removal takes it off the list: until then a rotation would
/// wrap to it, so every such device is removed in the same post.
pub(super) fn remove(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    use super::chain::{self, Me, need_person};
    need_person(
        ctx,
        "gruntas machines remove takes a machine off your list and rotates your key",
        false,
    )?;
    let wanted = args
        .first()
        .map(|a| a.trim())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| {
            Error::from(
                Problem::new("missing_argument", "Name the machine to remove")
                    .why("gruntas machines lists them")
                    .fix("Like this", "gruntas machines remove <name>"),
            )
        })?
        .to_string();
    let me = Me::load(ctx)?;
    let client = keyed_client(ctx, "gruntas machines remove")?;
    let v = chain::verified(ctx, &client, &me)?;
    // A machine by what it answers to (the machine names spec, D8,
    // R-NAME-5); else any device on the list by its name.
    // The names live in the harness's sync, which is Unix-only: elsewhere a
    // device is found by its chain name, as before.
    #[cfg(unix)]
    let named = super::synced::keys(ctx).ok().and_then(|k| {
        Some(super::synced::named(
            ctx,
            &k,
            &super::synced::signed(ctx, &k, "gruntas machines remove").ok()?,
        ))
    });
    #[cfg(unix)]
    let resolution = named.as_ref().map(|n| n.resolve(&wanted));
    #[cfg(not(unix))]
    let resolution: Option<
        Result<
            &gruntas_client::machine_names::Machine,
            gruntas_client::machine_names::ResolveError,
        >,
    > = None;
    let (resolved, unknown) = match resolution {
        Some(Ok(m)) => (
            v.chain
                .devices()
                .iter()
                .find(|d| d.id().to_string() == m.device),
            None,
        ),
        Some(Err(e @ gruntas_client::machine_names::ResolveError::Ambiguous { .. })) => {
            return Err(fail(e.code(), printable(&e.to_string())));
        }
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    let target = resolved
        .or_else(|| {
            v.chain
                .devices()
                .iter()
                .find(|d| gruntas_client::device_chain::same_name(&d.name, &wanted))
        })
        .ok_or_else(|| {
            if let Some(e) = &unknown {
                return fail("no_such_device", printable(&e.to_string()));
            }
            let names: Vec<String> = v
                .chain
                .devices()
                .iter()
                .filter(|d| d.kind != Kind::Recovery)
                .map(|d| format!("'{}'", printable(&d.name)))
                .collect();
            fail(
                "no_such_device",
                format!(
                    "no machine on your list is called '{}'. It has {}",
                    printable(&wanted),
                    names.join(", ")
                ),
            )
        })?;
    if target.kind == Kind::Recovery {
        return Err(Problem::new(
            "recovery_not_removable",
            "The recovery kit can't be removed, only replaced",
        )
        .fix("Replace it", "gruntas machines recovery new")
        .into());
    }
    if target.id() == me.device.id() {
        return Err(Problem::new("removing_this_device", "That is the machine you're on")
            .why("Remove it from another of your machines, or with the recovery kit on a new machine")
            .fix_elsewhere("With the recovery kit, on a new machine", "gruntas sync recover")
            .into());
    }
    let listed = chain::listed_devices(ctx, &client);
    let targets = removals(
        target,
        &chain::revoked_on_dashboard(&v.chain, &listed),
        me.device.id(),
    );
    finish(ctx, &me, &v, &targets)
}

/// The devices a removal of `target` takes off: it, and every other device
/// revoked on the dashboard and still on the list, but never this one.
fn removals<'a>(
    target: &'a ChainDevice,
    revoked: &[&'a ChainDevice],
    me: DeviceId,
) -> Vec<&'a ChainDevice> {
    let mut out = vec![target];
    out.extend(
        revoked
            .iter()
            .copied()
            .filter(|d| d.id() != target.id() && d.id() != me),
    );
    out
}

/// Asks, signs in again, and posts the removal of `targets` with the key
/// rotated to everything else on the list. `gruntas sync status` comes here
/// too, to finish a dashboard Revoke.
pub(super) fn finish(
    ctx: &mut Ctx,
    me: &super::chain::Me,
    v: &super::chain::Verified,
    targets: &[&ChainDevice],
) -> Result<(), Error> {
    use super::chain::describe;
    let gone = |d: &ChainDevice| targets.iter().any(|t| t.id() == d.id());
    let names = targets
        .iter()
        .map(|t| format!("'{}'", printable(&t.name)))
        .collect::<Vec<_>>()
        .join(" and ");
    let kept: Vec<String> = v
        .chain
        .devices()
        .iter()
        .filter(|d| !gone(d))
        .map(|d| describe(d, &v.entries))
        .collect();
    let _ = writeln!(
        ctx.io.stderr,
        "Remove {names}? {} refused at once, and your key is rotated to:\n  {}",
        if targets.len() == 1 {
            "It is"
        } else {
            "They are"
        },
        kept.join(", ")
    );
    if targets.len() > 1 {
        let _ = writeln!(
            ctx.io.stderr,
            "(Every device revoked on the dashboard is removed with it: a new key must not reach one.)"
        );
    }
    let q = crate::output::problem::Question::yes_no("remove", "Remove?").person_only();
    if !super::input::confirm(ctx, &q, None)? {
        return Err(crate::output::errors::cancelled());
    }
    carry_out(ctx, me, v, targets)
}

/// The removal of `targets` once the person has said yes to it: signed in
/// again, the key rotated to everything else on the list, and posted.
/// `gruntas telegram` comes here after its own question (D6).
pub(super) fn carry_out(
    ctx: &mut Ctx,
    me: &super::chain::Me,
    v: &super::chain::Verified,
    targets: &[&ChainDevice],
) -> Result<(), Error> {
    use super::chain::{self, now, post_of};
    let names = targets
        .iter()
        .map(|t| format!("'{}'", printable(&t.name)))
        .collect::<Vec<_>>()
        .join(" and ");
    let client = chain::signed_in(ctx, gruntas_api::LoginAction::RemoveDevice)?;
    let keys = chain::held_keys(ctx)?.ok_or_else(chain::not_set_up)?;
    let changes = targets
        .iter()
        .map(|d| Change::Remove(Subject::of(d)))
        .collect();
    let (next, batch) = v
        .chain
        .batch(keys.newest(), changes, me.device.id(), &me.signing, now())
        .map_err(|e| fail("sync_setup_failed", e.0))?;
    // Lock mode a removed machine set outlives it (D9, B10): its open
    // locks signed again here first, also ones this machine never read.
    #[cfg(all(feature = "harness", unix))]
    carry_locks(ctx, me, v, &client, &keys, targets);
    me.sign(&client)
        .append_device_list(&post_of(&batch))
        .map_err(|e| match e.code().as_str() {
            "device_list_stale" => Problem::new(
                "device_list_stale",
                "Your machine list changed while this ran, so nothing was removed",
            )
            .fix(
                "Try again",
                match targets {
                    [one] => match printable(&one.name) {
                        n if n.contains(char::is_whitespace) => {
                            format!("gruntas machines remove {n:?}")
                        }
                        n => format!("gruntas machines remove {n}"),
                    },
                    _ => "gruntas machines remove <name>".to_string(),
                },
            )
            .into(),
            _ => e,
        })?;
    chain::keep(ctx, &v.entries, &next, &batch, me, chain::older_of(&keys))?;
    let summary = format!(
        "Removed {names}. New sessions are sealed under key generation {}; what a removed device already copied, it may keep",
        next.generation()
    );
    let data = json!({ "removed": targets.iter().map(|t| json!({ "id": t.id().to_string(), "name": printable(&t.name) })).collect::<Vec<_>>(), "generation": next.generation() });
    chain::say(ctx, data, summary)
}

/// The open locks of each of `targets`, carried by this machine
/// (`add_link::carry_locks`) before they leave the list. A carry that
/// fails is said and the removal goes on: a stolen machine is never kept
/// on the list for it.
#[cfg(all(feature = "harness", unix))]
fn carry_locks(
    ctx: &mut Ctx,
    me: &super::chain::Me,
    v: &super::chain::Verified,
    client: &gruntas_api::Client,
    keys: &gruntas_client::user_key::UserKeys,
    targets: &[&ChainDevice],
) {
    let signed = me.sign(client);
    let carried = (|| {
        let person = signed.user_id().map_err(|e| e.to_string())?;
        let home = gruntas_api::home::dir(ctx.io.env).map_err(|e| e.to_string())?;
        let w = gruntas_harness::sync::add_link::Writer {
            api: &signed,
            person: &person,
            keys,
            chain: &v.chain,
            device: me.device.id(),
            signing: &me.signing,
        };
        targets
            .iter()
            .try_for_each(|t| gruntas_harness::sync::add_link::carry_locks(&w, &home, &t.id()))
    })();
    if let Err(e) = carried {
        // Lock mode may have lapsed with the removed machine: its one way
        // back, from a terminal here.
        let mut lines = vec![format!(
            "{} Lock mode the removed machine set may not hold on your other machines: {}",
            crate::output::ui::Glyph::Warn.paint(ctx.colour),
            printable(&e)
        )];
        lines.extend(crate::output::ui::hint_lines(
            ctx.colour,
            "To turn it on again, in a terminal here",
            "gruntas config set join code",
        ));
        let _ = writeln!(ctx.io.stderr, "{}", lines.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::device_chain::Chain;
    use gruntas_client::e2e::{DeviceKey, SigningKey};

    /// D7: removing one device also removes every other device revoked on
    /// the dashboard, so no rotation wraps the new key to one — and never
    /// this device, nor the named one twice.
    #[test]
    fn d7_a_removal_sweeps_in_the_dashboard_revoked_devices() {
        let subject = |name: &str| Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: DeviceKey::generate().public(),
            signing: SigningKey::generate().public(),
        };
        let (me, key) = (subject("laptop"), SigningKey::generate());
        let me = Subject {
            signing: key.public(),
            ..me
        };
        let (chain, batch) = Chain::start(me.clone(), &key, None, 1_000).unwrap();
        let (a, b) = (subject("old"), subject("stolen"));
        let (chain, _) = chain
            .batch(
                &batch.newest,
                vec![Change::Add(a), Change::Add(b)],
                me.id(),
                &key,
                1_001,
            )
            .unwrap();
        let find = |n: &str| chain.devices().iter().find(|d| d.name == n).unwrap();
        let (old, stolen, mine) = (find("old"), find("stolen"), find("laptop"));
        let got: Vec<_> = removals(old, &[stolen, old, mine], me.id())
            .into_iter()
            .map(|d| d.name.clone())
            .collect();
        assert_eq!(got, ["old", "stolen"]);
        // And the batch that carries them rotates once per removal, wrapped
        // only to what is left.
        let (next, posted) = chain
            .batch(
                &batch.newest,
                vec![
                    Change::Remove(Subject::of(old)),
                    Change::Remove(Subject::of(stolen)),
                ],
                me.id(),
                &key,
                1_002,
            )
            .unwrap();
        assert_eq!(next.generation(), 3);
        assert_eq!(posted.links.len(), 2);
        assert_eq!(
            posted.wraps.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
            [me.id()]
        );
    }
}
