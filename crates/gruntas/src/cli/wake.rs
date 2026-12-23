//! `gruntas machines wake <machine>` and the MCP tool gruntas_wake (FL23):
//! wake one of the person's machines that sleeps, over the LAN. A magic
//! packet crosses no router, so an awake machine of the person's on the
//! sleeper's subnet sends it — this one first (`gruntas_harness::sync::wake`)
//! — and the command waits up to 3 minutes for the sleeper to announce itself.
//! A machine's hardware address is only ever read from its sealed
//! announcement and sealed to the sending machine: it is never printed.

use super::Ctx;
use super::synced::{keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::e2e::DeviceId;
use gruntas_client::presence::Announcement;
use gruntas_harness::sync::hosts::Announced;
use gruntas_harness::sync::wake::{self as plan, Reach, Sender};
use serde_json::{Value, json};
use std::time::Instant;

/// `gruntas machines wake <machine>`.
pub(super) fn wake(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [machine] = args else {
        return Err(Problem::new("missing_argument", "Name the machine to wake")
            .why("gruntas machines lists them, and the asleep ones")
            .fix("Like this", "gruntas machines wake <machine>")
            .into());
    };
    let human = ctx.format == Format::Human;
    let (text, data) = act(ctx, machine, &mut |line| {
        if human {
            eprintln!("gruntas: {line}");
        }
    })?;
    if human {
        let _ = writeln!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, text)
}

/// gruntas_wake: the command's own code, run in this process.
pub fn tool(args: &Value) -> Result<(String, Value), Error> {
    let machine = args
        .get("machine")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .ok_or_else(|| {
            fail(
                "bad_arguments",
                "gruntas_wake takes machine: the machine to wake, as gruntas_machines lists it",
            )
        })?;
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        act(ctx, machine, &mut |_| {})
    })
}

/// Every machine's announcement, opened, with its registry-side state.
fn announced(api: &gruntas_api::Client, k: &super::synced::Keys) -> Result<Vec<Announced>, Error> {
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    Ok(presences
        .into_iter()
        .filter_map(|p| {
            let device = DeviceId::parse(&p.device)?;
            let announcement =
                gruntas_client::presence::open(&p.sealed, &device, &k.user, &k.chain).ok()?;
            Some(Announced {
                online: p.online,
                updated_at: p.updated_at,
                announcement,
            })
        })
        .collect())
}

/// The wake, said as `say` goes along: the text and the data it ends in.
fn act(
    ctx: &mut Ctx,
    reference: &str,
    say: &mut dyn FnMut(&str),
) -> Result<(String, Value), Error> {
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas machines wake")?;
    let named = super::synced::named(ctx, &k, &api);
    let device = super::synced::find_host(&k.chain, &named, reference)?.id();
    if device == k.device {
        return Err(fail(
            "bad_arguments",
            "that is this machine, which is awake",
        ));
    }
    let name = named.shown(&device.to_string()).map_or_else(
        || super::agents::name_of(&k, &device.to_string()),
        |n| super::sync::printable(&n),
    );
    let all = announced(&api, &k)?;
    let target = all.iter().find(|a| a.announcement.device.eq_ignore_ascii_case(&device.to_string())).ok_or_else(|| fail("not_announced", format!("{name} has never announced itself, so gruntas knows no way to wake it: run gruntas server install on it, and leave it awake for a minute")))?;
    if target.online && !target.announcement.asleep {
        return Ok((
            format!("{name} is already awake"),
            json!({"machine": name, "device": device.to_string(), "woke": true, "alreadyAwake": true}),
        ));
    }
    let here = gruntas_harness::wake::subnets(&gruntas_harness::wake::System);
    let me = k.device.to_string();
    let peers: Vec<&Announcement> = all
        .iter()
        .filter(|a| {
            a.online
                && a.announcement.device != me
                && !a
                    .announcement
                    .device
                    .eq_ignore_ascii_case(&device.to_string())
        })
        .map(|a| &a.announcement)
        .collect();
    let route = plan::route(&target.announcement, &here, &peers)
        .map_err(|e| fail(e.code(), e.says(&name)))?;
    let reach = Reach {
        api: &api,
        keys: &k.user,
        chain: &k.chain,
        device: &k.device,
    };
    let sender = match route.sender {
        Sender::Here => "this machine".to_string(),
        Sender::Peer(p) => super::sync::printable(&p.name),
    };
    say(&format!(
        "asking {sender} to send the wake packet on {} for {name}…",
        route.subnet
    ));
    let before = target.updated_at.clone();
    let by = plan::send(&reach, &gruntas_harness::wake::System, &route)
        .map_err(|(code, message)| fail(&code, super::sync::printable(&message)))?;
    say(&format!(
        "sent by {by}; waiting up to {} minutes for {name} to announce itself…",
        plan::WAIT.as_secs() / 60
    ));
    let began = Instant::now();
    let mut up = || {
        announced(&api, &k)
            .ok()
            .and_then(|all| {
                all.into_iter().find(|a| {
                    a.announcement
                        .device
                        .eq_ignore_ascii_case(&device.to_string())
                })
            })
            .is_some_and(|a| plan::woke(&before, &a))
    };
    let woke = plan::wait(
        plan::WAIT,
        plan::EVERY,
        &|| began.elapsed(),
        &std::thread::sleep,
        &mut up,
    );
    let took = began.elapsed().as_secs();
    if !woke {
        return Err(fail("wake_timeout", plan::silent(&name, plan::WAIT)));
    }
    let data = json!({"machine": name, "device": device.to_string(), "woke": true, "alreadyAwake": false, "sentBy": by, "subnet": route.subnet, "wokeAfterSeconds": took});
    Ok((
        format!("{name} is awake (it announced {took} s after the wake packet, sent by {by})"),
        data,
    ))
}
