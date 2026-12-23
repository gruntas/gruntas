//! `gruntas sync sessions`, `gruntas sync host` and `gruntas sync attach`: a
//! session running on one machine, watched and steered from another
//! (engineering/harness.md → Sync). The bridge and the viewer are
//! `gruntas_harness::sync`; this is the command line around them.
//!
//! - `sessions`: the synced sessions this machine can open, from their
//!   sealed indexes.
//! - `host <session>`: this machine's daemon runs the session, and the
//!   bridge holds its lease and syncs it until interrupted. The session is
//!   one this machine already has; any other id is refused up front.
//! - `take <session>`: moves it here from the machine hosting it
//!   (R-HAND-1): checked first that it can run here, then the host
//!   checkpoints, ships its uncommitted work and hands its lease over; the
//!   work lands in a fresh worktree of this clone, and this machine hosts
//!   the session from there until interrupted.
//! - `attach <session>`: follows it from another machine, as stream-json
//!   on stdout, terminal or not, each line typed on stdin a prompt to it, queued while no
//!   host is online, or a command: `/approve`, `/allow-session` and `/deny`
//!   a request, `/interrupt` or `/steer` the turn, `/model` to switch its
//!   model, `/switch` to take a rate limit's offer, or `/interrupt` one of
//!   its subagents by its session id (R-SUB-12). Stdin's end ends it once
//!   every command sent is answered.
//! - `new --host <name> --cwd <dir> "<prompt>"`: starts a session on another
//!   of the person's machines (R-HOST-4), checked first against what it
//!   announced, then follows it as `attach` does.
//!
//! The relay is `GRUNTAS_RELAY_URL`, else the reference relay on this
//! machine (`gruntas relay serve`), until the hosted relay has a published
//! address.

use super::Ctx;
use super::sessions::SyncedRow;
use super::sync::{keyed_client, keystore};
use gruntas_api::{Client, Error, fail};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::machine_names::ResolveError;
use gruntas_client::user_key::UserKeys;
use gruntas_harness::sync::machine_names::{self, Named};
use gruntas_harness::sync::{host, viewer};
use serde_json::json;
use std::sync::Arc;

pub(super) struct Keys {
    pub(super) device: DeviceId,
    signing: SigningKey,
    pub(super) user: UserKeys,
    /// The device list as this machine last verified it.
    pub(super) chain: Chain,
}

pub(super) fn keys(ctx: &Ctx) -> Result<Keys, Error> {
    let ks = keystore(ctx)?;
    let device = ks
        .device()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| crate::output::errors::not_set_up("This machine holds no sync keys yet"))?
        .id();
    // Every session key is sealed under the person's user key, so a
    // machine without it has nothing to open or seal with.
    let user = ks
        .user_keys()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| crate::output::errors::not_set_up("This machine holds no user key yet"))?;
    // Whose signatures a session record is checked against, and the
    // generation a new session is sealed under: the list as this machine
    // keeps it, verified again from entry 0 — brought up to date first by
    // `current` wherever anything is sealed. Without it nothing opens or
    // seals.
    let chain = ks
        .device_list()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| {
            crate::output::errors::not_set_up(
                "This machine has not checked your list of machines yet",
            )
        })?;
    let user = user
        .verified_by(&chain)
        .map_err(|e| fail("keys_unreadable", e.0))?;
    let signing = ks.signing_key().map_err(|e| fail("keys_unreadable", e))?;
    Ok(Keys {
        device,
        signing,
        user,
        chain,
    })
}

impl Keys {
    /// This device's signing key, for what it signs itself.
    pub(super) fn signing(&self) -> Result<SigningKey, Error> {
        SigningKey::from_secret(&*self.signing.secret_bytes())
            .map_err(|e| fail("keys_unreadable", e.to_string()))
    }
}

/// Before a session is hosted or attached to — and so before anything new
/// is sealed — the list kept here extended from the registry and verified,
/// and a newer user key taken up (`chain::before_sealing`), so the keys
/// `keys` reads next are the ones the list leaves current. A machine with
/// no list kept, or cut off from the registry, seals nothing: never under
/// a generation a removed device may hold.
pub(super) fn current(ctx: &Ctx) -> Result<(), Error> {
    let me = super::chain::Me::load(ctx)?;
    let client = keyed_client(ctx, "sync")?;
    super::chain::before_sealing(ctx, &client, &me).map(|_| ())
}

/// The registry client for this machine's sync calls, signed by its own
/// key: leases, chunks, the index, relay tickets and every session read act
/// as this device.
pub(super) fn signed(ctx: &Ctx, k: &Keys, what: &str) -> Result<Client, Error> {
    let key = SigningKey::from_secret(&*k.signing.secret_bytes())
        .map_err(|e| fail("keys_unreadable", e.to_string()))?;
    Ok(keyed_client(ctx, what)?
        .signed_by(gruntas_client::e2e::DeviceSigner::new(k.device, key).shared()))
}

/// The relay a sync link dials: `GRUNTAS_RELAY_URL` when set, else the hosted
/// relay beside a production registry (`gruntas_api::hosted_relay`), else the local stand-in (`gruntas relay
/// serve`) that a stand-in or custom registry is run beside.
fn relay(ctx: &Ctx, base_url: &str) -> String {
    relay_for(&ctx.env("GRUNTAS_RELAY_URL"), base_url)
}

fn relay_for(asked: &str, base_url: &str) -> String {
    if !asked.trim().is_empty() {
        return asked.trim().to_string();
    }
    gruntas_api::hosted_relay(base_url).map_or_else(
        || format!("ws://{}", super::relay::DEFAULT_ADDR),
        str::to_string,
    )
}

/// Direct paths beside the relay (R-NET-1): offered whenever the local
/// tailscaled answers and is up, a viewer's ticket checked as the relay
/// checks it, with the registry's ticket public keys (`ticket_keys`).
/// Without them there is no direct listener, never a weaker one: nothing
/// but a ticket may let a device in. Either missing, the host says why in
/// one line and goes by the relay; Tailscale is asked first, so a machine
/// without it asks the registry nothing more. `GRUNTAS_TAILSCALE_SAME_USER=1`
/// also requires tailscaled to name the far end as this tailnet user
/// (R-NET-3). The LAN address is offered only with `GRUNTAS_DIRECT_LAN=1`: it
/// is off the tailnet, so plain `ws://` there is reachable by the whole
/// network. With it, a machine without Tailscale offers the LAN alone,
/// advertised over mDNS.
fn direct(
    ctx: &mut Ctx,
    api: &Client,
) -> Result<Option<gruntas_harness::sync::direct::Config>, Error> {
    let socket = gruntas_harness::sync::tailscale::socket(ctx.io.env);
    // A named file that does not read is a mistake said at once, Tailscale
    // up or not.
    let named = named_ticket_keys(ctx)?;
    let (same_user, lan) = (
        ctx.env("GRUNTAS_TAILSCALE_SAME_USER") == "1",
        ctx.env("GRUNTAS_DIRECT_LAN") == "1",
    );
    // With the LAN offered, Tailscale not running leaves the LAN, found
    // over mDNS too (ticket 27); the listener says if there is none.
    let roster = match gruntas_harness::sync::direct::running(&socket) {
        Err(why) if !lan || same_user => Err(why),
        _ => named.map_or_else(|| fetched_ticket_keys(ctx, api), Ok),
    };
    let roster = match roster {
        Ok(roster) => roster,
        Err(why) => {
            let _ = writeln!(
                ctx.io.stderr,
                "gruntas: no direct path ({why}); the session goes by the relay"
            );
            return Ok(None);
        }
    };
    Ok(Some(gruntas_harness::sync::direct::Config {
        socket,
        roster,
        same_user,
        lan,
        lan_at: None,
        stop: None,
        whois_kept: None,
        lan_check: None,
    }))
}

/// Where the registry's ticket keys are kept between hostings, in gruntas's
/// cache: `{"registry": "<base url>", "fetchedMs": <ms>, "ticketKeys": {...}}`.
const TICKET_KEYS_CACHE: &str = "relay-ticket-keys.json";

/// How long kept keys stand in for a registry that does not answer. A key
/// the registry stops publishing — retired, or pulled — is trusted no
/// longer than this after the last fetch that listed it.
const TICKET_KEYS_KEPT_MS: i64 = 24 * 60 * 60 * 1000;

/// The keys `GRUNTAS_RELAY_TICKET_KEYS` names a file of (the one `gruntas relay
/// serve --ticket-keys` reads), for a stand-in registry: they win over the
/// registry's. None when it is unset; a file that does not read is an error.
fn named_ticket_keys(ctx: &Ctx) -> Result<Option<gruntas_harness::relay::Roster>, Error> {
    let named = ctx.env("GRUNTAS_RELAY_TICKET_KEYS");
    let named = named.trim();
    if named.is_empty() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(named).map_err(|e| {
        fail(
            "bad_ticket_keys",
            format!("GRUNTAS_RELAY_TICKET_KEYS names {named}, which could not be read: {e}"),
        )
    })?;
    gruntas_harness::relay::Roster::parse(&text)
        .map(Some)
        .map_err(|e| fail("bad_ticket_keys", e))
}

/// The registry's own ticket keys, from `GET /v1/relay/ticket_keys`, or
/// why there are none: fetched at every hosting — so a rotation's next
/// key, published before the registry signs with it, reaches the next
/// session with nothing reinstalled — and kept (`kept_keys`).
fn fetched_ticket_keys(ctx: &Ctx, api: &Client) -> Result<gruntas_harness::relay::Roster, String> {
    use gruntas_harness::relay::Roster;
    let cache = gruntas_api::home::dir(ctx.io.env)
        .ok()
        .map(|h| h.join(gruntas_api::home::CACHE).join(TICKET_KEYS_CACHE));
    let now = jiff::Timestamp::now().as_millisecond();
    let v = match api.relay_ticket_keys() {
        Ok(v) => v,
        Err(e) => {
            let why = format!(
                "the registry's relay ticket keys could not be fetched: {}",
                e.code()
            );
            let kept = if unreachable(&e) {
                cache
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .and_then(|text| kept_keys(&text, &api.base_url, now))
            } else {
                None
            };
            return kept.ok_or(why);
        }
    };
    let keys = json!({"registry": api.base_url, "fetchedMs": now, "ticketKeys": v["ticketKeys"]});
    let roster = Roster::parse(&keys.to_string())
        .map_err(|e| format!("the registry's relay ticket keys do not read: {e}"))?;
    // By rename, so a host starting beside another never reads half a file.
    if let Some(path) = cache.filter(|p| {
        p.parent()
            .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
    }) {
        let tmp = path.with_file_name(format!(".{TICKET_KEYS_CACHE}.{}", std::process::id()));
        if std::fs::write(&tmp, format!("{keys}\n"))
            .and_then(|()| std::fs::rename(&tmp, &path))
            .is_err()
        {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    Ok(roster)
}

/// Whether a failed fetch leaves the kept keys standing: only when the
/// registry could not be reached or was briefly unable to answer (nothing
/// answered, 429, a 5xx), never when it answered what it meant — a 404
/// from a registry that publishes none, or `relay_tickets_unconfigured`.
pub(super) fn unreachable(e: &Error) -> bool {
    (e.status == 0 || e.status == 429 || e.status >= 500)
        && e.code() != "relay_tickets_unconfigured"
}

/// The keys kept in `text`: read back only for the registry they were
/// fetched from, and only within `TICKET_KEYS_KEPT_MS` of that fetch.
fn kept_keys(text: &str, registry: &str, now_ms: i64) -> Option<gruntas_harness::relay::Roster> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let fetched = v["fetchedMs"].as_i64()?;
    if v["registry"] != registry
        || now_ms.saturating_sub(fetched) > TICKET_KEYS_KEPT_MS
        || fetched > now_ms
    {
        return None;
    }
    gruntas_harness::relay::Roster::parse(text).ok()
}

/// `gruntas machines` (R-NET-4, R-HOST-3): the machines of yours that host
/// synced sessions, from the registry's sessions and your device list, each
/// marked hosting when it holds one's lease now and direct when the
/// tailnet reaches it — no tag, and no step in the Tailscale admin
/// console. Tailscale not answering here leaves the list whole, with no
/// machine marked direct. And every machine that announced itself, hosting
/// or not: online or when it was last seen, its version, its instances and
/// its directories. An announcement that does not open here is counted,
/// never shown. Each machine's row adds what it announced of its capacity,
/// its repositories and whether it accepts handed-over tasks, and under the
/// table, when the current directory is a clone with an origin, whether each
/// machine is `ready` for that repository or the fix.
pub(super) fn machines(ctx: &mut Ctx) -> Result<(), Error> {
    machines_or_one(ctx, None)
}

/// `gruntas machines show <name>` (CLI language D10): one machine's key and
/// value, by any name it answers to.
pub(super) fn machine_show(ctx: &mut Ctx, name: &str) -> Result<(), Error> {
    machines_or_one(ctx, Some(name))
}

fn machines_or_one(ctx: &mut Ctx, only: Option<&str>) -> Result<(), Error> {
    use gruntas_harness::sync::{hosts::Announced, tailscale};
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas machines")?;
    // A removed device is refused here (`device_revoked`), in the
    // registry's own words. A registry that keeps no presences yet has
    // none to list.
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    let (listed, _) = viewer::list(&api, &k.user, &k.chain)?;
    let mut unopened = 0;
    let announced: Vec<Announced> = presences
        .into_iter()
        .filter_map(|p| {
            let opened = DeviceId::parse(&p.device)
                .ok_or_else(|| "not a device id".to_string())
                .and_then(|d| gruntas_client::presence::open(&p.sealed, &d, &k.user, &k.chain));
            match opened {
                Ok(announcement) => Some(Announced {
                    online: p.online,
                    updated_at: p.updated_at,
                    announcement,
                }),
                Err(_) => {
                    unopened += 1;
                    None
                }
            }
        })
        .collect();
    let status = tailscale::status(&tailscale::socket(ctx.io.env))
        .ok()
        .filter(|s| s.running());
    let hosts = gruntas_harness::sync::hosts::hosts(
        &listed,
        &announced,
        &k.chain,
        &k.device.to_string(),
        status.as_ref(),
    );
    let named = hosts_named(ctx, &k, &api, &hosts, status.as_ref());
    let views: Vec<_> = hosts.iter().map(|h| named.view(&h.device)).collect();
    let shown = |i: usize| {
        views[i]
            .as_ref()
            .map_or_else(|| hosts[i].name.clone(), machine_names::label)
    };
    let here = repository_here();
    // This machine is the one asking: whether it would take a task from
    // itself is no question, so it has no readiness to show.
    // On the tailnet — which this machine is whenever its Tailscale is up —
    // or announced and not lapsed.
    let online: Vec<bool> = hosts
        .iter()
        .map(|h| {
            (if h.this_machine {
                status.is_some()
            } else {
                h.direct()
            }) || h.announced.as_ref().is_some_and(|a| a.online)
        })
        .collect();
    let ready: Vec<Option<String>> = hosts
        .iter()
        .zip(&online)
        .map(|(h, online)| {
            let (origin, url) = here.as_ref().filter(|_| !h.this_machine)?;
            Some(match &h.announced {
                None => "not running: run gruntas there".to_string(),
                Some(_) if !online => "not running: run gruntas there".to_string(),
                Some(a) => gruntas_harness::sync::hosts::fix(&a.announcement, origin, url)
                    .unwrap_or_else(|| "ready".into()),
            })
        })
        .collect();
    // Whether each asleep machine can be woken, and if not why (FL23).
    let wakes = wake_states(&hosts, &k.device.to_string());
    // Teammates' shared machines in this checkout's workspace (the
    // clusters spec, R-CLU-21), as placement would weigh them for this
    // repository: usable, or the reason and its fix.
    let (team, shared) = match super::chain::home(ctx) {
        Ok(home) => gruntas_harness::sync::team::team(
            &api,
            &k.chain,
            &k.user,
            k.device,
            &home,
            std::path::Path::new("."),
            false,
        ),
        Err(_) => Default::default(),
    };
    let no_model = gruntas_client::protocol::ModelRef {
        instance: String::new(),
        model: String::new(),
    };
    let (origin, url) = here.clone().unwrap_or_default();
    let ask = gruntas_harness::sync::placement::Ask {
        origin: &origin,
        clone_url: &url,
        model: &no_model,
        exact: false,
        host: None,
        needs: &[],
        task_memory: None,
    };
    let teammates: Vec<(&gruntas_harness::sync::placement::Candidate, Option<String>)> = shared
        .iter()
        .map(|c| {
            (
                c,
                gruntas_harness::sync::placement::teammate_ruled_out(c, &ask, &team, false),
            )
        })
        .collect();
    // This machine's learned sizes, for inspection (FL16): its own, never
    // another's.
    let learned = super::chain::home(ctx)
        .ok()
        .map(|home| gruntas_harness::sizes::sizes(&home));
    let now = jiff::Timestamp::now();
    let this_version = super::VERSION;
    let rows: Vec<super::machines_view::Machine> = hosts
        .iter()
        .zip(&online)
        .enumerate()
        .map(|(i, (h, online))| {
            let a = h.announced.as_ref();
            let r = a.map(|a| &a.announcement);
            let c = r.and_then(|r| r.capacity.as_ref());
            let mut looks = if h.silent() {
                vec![format!(
                    "is not running: on it, run gruntas (as {})",
                    super::sync::printable(views[i].as_ref().map_or(&h.name, |v| &v.name))
                )]
            } else {
                looks_of(a, *online, wakes[i].as_ref(), now, this_version)
            };
            // Taking no work says why once: not again as "can't take work here".
            let refusing = r.is_some_and(|r| r.not_accepting().is_some());
            if let Some(fix) = ready[i]
                .as_ref()
                .filter(|r| *r != "ready" && !h.silent() && *online && !refusing)
            {
                looks.push(format!(
                    "can't take work here: {}",
                    super::sync::printable(fix)
                ));
            }
            // A15: gone once it can, or once the machine that has it sends it.
            looks.extend(
                r.and_then(|r| super::ready::cant_fetch(&shown(i), &r.cant_fetch))
                    .map(|l| super::sync::printable(&l)),
            );
            let mut detail: Vec<(String, String)> = Vec::new();
            if let Some(v) = views[i].as_ref() {
                detail.push(("Name".into(), super::sync::printable(v.typed())));
                if !v.aliases.is_empty() {
                    detail.push(("Also".into(), super::sync::printable(&v.aliases.join(", "))));
                }
            }
            detail.push(("System".into(), super::sync::printable(&h.os)));
            detail.extend(detail_of(a, now, &jiff::tz::TimeZone::system()));
            // How it is reached, from here: as the old rows said it.
            let reach = match (&h.tailnet, &h.peer) {
                _ if h.this_machine => "this machine",
                _ if status.is_none() => "Tailscale is not running here",
                (_, Some(p)) if p.online => "reachable directly",
                (_, Some(_)) => "offline on the tailnet",
                (Some(_), None) => "not on this tailnet",
                (None, None) => "no tailnet address known",
            };
            detail.push(("Reach".into(), reach.into()));
            let n = if h.sessions == 1 {
                "1 session".to_string()
            } else {
                format!("{} sessions", h.sessions)
            };
            detail.push((
                "Hosts".into(),
                if h.hosting {
                    format!("{n}, hosting one now")
                } else {
                    n
                },
            ));
            // An offline machine's last figures are no figures now.
            let c = c.filter(|_| *online && !h.silent());
            let mut answers_to = vec![h.name.clone()];
            if let Some(v) = views[i].as_ref() {
                answers_to.push(v.typed().to_string());
                answers_to.extend(v.aliases.iter().cloned());
            }
            super::machines_view::Machine {
                name: super::sync::printable(&shown(i)),
                answers_to,
                this_machine: h.this_machine,
                online: *online,
                silent: h.silent(),
                slots: c.map(|c| {
                    (
                        u64::from(c.agent_slots.in_use),
                        u64::from(c.agent_slots.total),
                    )
                }),
                load: c.map(|c| c.load_1m / f64::from(c.cores.max(1))),
                free: c.map(|c| c.free_memory),
                ready: r
                    .filter(|_| c.is_some())
                    .map_or(0, |r| r.instances.iter().filter(|i| i.ready).count()),
                not_ready: r
                    .filter(|_| c.is_some())
                    .map_or(0, |r| r.instances.iter().filter(|i| !i.ready).count()),
                looks,
                detail,
            }
        })
        .collect();
    // `show`: the one machine the name picks, by the label the table prints.
    let one = match only {
        Some(name) => match super::machines_view::find(&rows, name) {
            Ok(i) => Some(i),
            Err(0) => {
                return Err(crate::output::errors::no_machine(&super::sync::printable(
                    name,
                )));
            }
            Err(_) => {
                return Err(fail(
                    "machine_ambiguous",
                    format!(
                        "{} names more than one of your machines: give its whole name",
                        super::sync::printable(name)
                    ),
                ));
            }
        },
        None => None,
    };
    if ctx.format == crate::output::Format::Json {
        let mut json_rows: Vec<_> = hosts
            .iter()
            .zip(online.iter().zip(&ready))
            .zip(&views)
            .zip(&wakes)
            .map(|(((h, (online, ready)), v), wake)| {
                let (dns, ips) = h.tailnet.as_ref().map_or((String::new(), Vec::new()), |t| (t.dns_name.clone(), t.ips.clone()));
                let a = h.announced.as_ref();
                let instances: Vec<_> = a.map(|a| &a.announcement.instances[..]).unwrap_or_default().iter().map(|i| json!({"name": i.name, "kind": i.kind, "ready": i.ready, "state": i.state, "fix": i.fix, "models": i.models, "limit": i.limit, "windows": i.windows})).collect();
                // The shown name and its handle; the names it also
                // answers to (R-NAME-4).
                json!({"device": h.device, "name": v.as_ref().map_or(&h.name, |v| &v.name), "handle": v.as_ref().map(|v| v.typed()), "chosen": v.as_ref().is_some_and(|v| v.chosen), "aliases": v.as_ref().map(|v| &v.aliases[..]).unwrap_or_default(), "chainName": h.name, "tailscale": v.as_ref().and_then(|v| v.tailscale.as_deref()), "os": h.os, "thisMachine": h.this_machine, "hosting": h.hosting, "online": online, "direct": h.direct(), "sessions": h.sessions, "dnsName": dns, "addresses": ips,
                    "announced": a.is_some(), "lastSeen": a.map(|a| &a.updated_at), "version": a.map(|a| &a.announcement.version), "instances": instances, "directories": a.map(|a| &a.announcement.directories[..]).unwrap_or_default(),
                    "capacity": a.and_then(|a| a.announcement.capacity.as_ref()), "repositories": a.map(|a| &a.announcement.repositories[..]).unwrap_or_default(), "accepting": a.is_some_and(|a| a.announcement.accepting),
                    "notAcceptingReason": a.and_then(|a| a.announcement.not_accepting()).map(|r| r.code()), "asleep": a.is_some_and(|a| a.announcement.asleep), "canWake": wake.as_ref().map(Result::is_ok), "cannotWakeBecause": wake.as_ref().and_then(|w| w.as_ref().err()).map(|e| e.code()), "attended": a.is_some_and(|a| a.announcement.attended), "bookableMemory": a.and_then(|a| a.announcement.bookable_memory), "learnedSizes": learned.as_ref().filter(|_| h.this_machine), "features": a.map(|a| &a.announcement.features[..]).unwrap_or_default(), "clonesOnDemand": a.is_some_and(|a| a.announcement.clones_on_demand), "cloned": a.map(|a| &a.announcement.cloned[..]).unwrap_or_default(), "here": ready,
                    "teammateSpend": a.and_then(|a| a.announcement.teammates.as_ref()).map(|t| &t.spend[..]).unwrap_or_default(),
                    "owner": "you", "clusters": a.map(|a| cluster_names(&a.announcement)).unwrap_or_default(), "teammateSlots": a.and_then(|a| a.announcement.teammates.as_ref()).map(|t| json!({"inUse": t.slots.in_use, "total": t.slots.total})),
                    "usable": own_reason(h.this_machine, *online, a, ready.as_deref()).is_none(), "reason": own_reason(h.this_machine, *online, a, ready.as_deref()),
                    "autoUpgrade": a.and_then(|a| a.announcement.auto_upgrade.as_ref())})
            })
            .collect();
        // D15: joined, and its server not seen (the macro is at its depth).
        // A15: whether it can take work as its server announces it, and what
        // it can't fetch.
        let now_ms = now.as_millisecond();
        for (row, h) in json_rows.iter_mut().zip(&hosts) {
            row["silent"] = json!(h.silent());
            let a = h.announced.as_ref();
            let why = gruntas_harness::sync::hosts::unready(
                a.map(|a| &a.announcement),
                a.is_some_and(|a| a.online),
                now_ms,
            );
            row["ready"] = json!(why.is_none());
            row["readyReason"] = json!(why);
            row["cantFetch"] = json!(
                a.map(|a| &a.announcement.cant_fetch[..])
                    .unwrap_or_default()
            );
        }
        if let Some(i) = one {
            return ctx.emit(&json!({"machine": json_rows[i]}).to_string());
        }
        json_rows.extend(teammates.iter().map(|(c, reason)| {
            let a = &c.announcement;
            let instances: Vec<_> = a.instances.iter().map(|i| json!({"name": i.name, "kind": i.kind, "ready": i.ready, "state": i.state, "models": i.models})).collect();
            let unready = gruntas_harness::sync::hosts::unready(Some(a), c.online, now_ms);
            json!({"device": a.device, "name": a.name, "os": a.os, "thisMachine": false, "online": c.online, "version": a.version, "instances": instances, "capacity": a.capacity, "accepting": a.accepting, "notAcceptingReason": a.not_accepting().map(|r| r.code()), "asleep": a.asleep, "attended": a.attended, "features": a.features,
                "owner": c.teammate.as_ref().map(|t| t.owner.as_str()), "clusters": cluster_names(a), "teammateSlots": a.teammates.as_ref().map(|t| json!({"inUse": t.slots.in_use, "total": t.slots.total})),
                "usable": reason.is_none(), "reason": reason, "ready": unready.is_none(), "readyReason": unready})
        }));
        return ctx.emit(&json!({"machines": json_rows, "repository": here.as_ref().map(|(origin, _)| origin), "tailscale": status.is_some(), "unopened": unopened, "recoveryReminder": super::recovery::reminder_due(&k.chain)}).to_string());
    }
    if let Some(i) = one {
        let _ = writeln!(
            ctx.io.stdout,
            "{}",
            super::machines_view::show_lines(&rows[i], ctx.colour).join("\n")
        );
        return Ok(());
    }
    let clients = k
        .chain
        .devices()
        .iter()
        .filter(|d| d.kind == gruntas_client::device_chain::Kind::Browser)
        .count();
    let mut lines = super::machines_view::table_lines(&rows, clients, ctx.colour);
    if unopened > 0 {
        lines.insert(
            1,
            format!(
                "{} {unopened} machine{} could not be read on this one",
                crate::output::ui::Glyph::Warn.paint(ctx.colour),
                if unopened == 1 { "" } else { "s" }
            ),
        );
    }
    if !teammates.is_empty() {
        lines.push(String::new());
        lines.push("Teammates' machines shared with you".to_string());
        for (c, reason) in &teammates {
            let a = &c.announcement;
            let owner = c.teammate.as_ref().map_or("", |t| t.owner.as_str());
            let state = if c.online { "online" } else { "offline" };
            let said = crate::output::ui::facts(
                ctx.colour,
                &[
                    super::sync::printable(&a.name),
                    format!("{}'s", super::sync::printable(owner)),
                    state.to_string(),
                    reason
                        .as_deref()
                        .map(super::sync::printable)
                        .unwrap_or_default(),
                ],
            );
            lines.extend(crate::output::ui::wrap(
                &said,
                72,
                &format!(
                    "{} ",
                    if reason.is_none() && c.online {
                        crate::output::ui::Glyph::Ok
                    } else {
                        crate::output::ui::Glyph::Warn
                    }
                    .paint(ctx.colour)
                ),
                "  ",
            ));
        }
    }
    // D5: while the person has one machine and no kit.
    if super::recovery::reminder_due(&k.chain) {
        lines.push(String::new());
        lines.push(super::recovery::REMINDER.to_string());
    }
    let _ = writeln!(ctx.io.stdout, "{}", lines.join("\n"));
    // A new machine that signed in, and the code to type on it: last, as it
    // waits on a person.
    super::pairing::show_offer(ctx);
    Ok(())
}

/// What to look at on a machine, each said after its name (CLI language
/// D10): offline or never announced, asleep and whether it can be woken,
/// taking no work and why, no free memory, a gruntas other than this one.
fn looks_of(
    a: Option<&gruntas_harness::sync::hosts::Announced>,
    online: bool,
    wake: Option<&Result<(), gruntas_harness::sync::wake::Unwakeable>>,
    now: jiff::Timestamp,
    this_version: &str,
) -> Vec<String> {
    let mut looks = Vec::new();
    if !online {
        looks.push(a.map_or_else(
            || "has not announced itself yet".to_string(),
            |a| format!("is offline, last seen {}", ago(&a.updated_at, now)),
        ));
    }
    let Some(r) = a.map(|a| &a.announcement) else {
        return looks;
    };
    if r.asleep {
        looks.push(match wake {
            Some(Ok(())) => "is asleep, and can be woken: gruntas machines wake".to_string(),
            Some(Err(e)) => format!("is asleep, and can't be woken: {}", e.shown()),
            None => "is asleep".to_string(),
        });
    } else if let Some(why) = r.not_accepting() {
        looks.push(match why {
            gruntas_client::presence::NotAccepting::OnBattery => {
                "takes no work: on battery".to_string()
            }
            _ => "takes no work: gruntas server accept on, there".to_string(),
        });
    }
    if online && r.capacity.as_ref().is_some_and(|c| c.free_memory == 0) {
        looks.push("has no free memory".to_string());
    }
    if online && r.version != this_version && this_version != "dev" {
        looks.push(format!(
            "runs gruntas {}",
            super::sync::printable(&r.version)
        ));
    }
    looks
}

/// The first release with auto-upgrade: a machine announcing an older one
/// can't reach it by itself (AU12).
const AUTO_UPGRADE_SINCE: &str = "2026.12.18";

/// What a machine older than auto-upgrade is shown, with what to run on it:
/// its server is restarted, never stopped (D16).
const OLDER_THAN_AUTO_UPGRADE: &str =
    "older than auto-upgrade: on it, run gruntas upgrade, then gruntas server restart";

/// Whether a machine that announces no auto-upgrade runs a release older
/// than auto-upgrade (R-AUP-17, AU12); never for a source build.
fn older_than_auto_upgrade(version: &str) -> bool {
    super::upgrade::version_less(version, AUTO_UPGRADE_SINCE)
}

/// A machine's key and value from its announcement, for `machines show`:
/// when it was seen, its version, capacity, accounts, upgrades, directories
/// (home as `~`), how it is reached, and teammates' spend on it.
fn detail_of(
    a: Option<&gruntas_harness::sync::hosts::Announced>,
    now: jiff::Timestamp,
    tz: &jiff::tz::TimeZone,
) -> Vec<(String, String)> {
    let mut detail: Vec<(String, String)> = Vec::new();
    let Some(a) = a else { return detail };
    let r = &a.announcement;
    detail.push((
        "Seen".into(),
        if a.online {
            "now".into()
        } else {
            ago(&a.updated_at, now)
        },
    ));
    detail.push(("Version".into(), super::sync::printable(&r.version)));
    // An offline machine's figures are as it last said them: not shown.
    if let Some(c) = r.capacity.as_ref().filter(|_| a.online) {
        detail.push((
            "Load".into(),
            format!(
                "{:.2} a core, {} cores",
                c.load_1m / f64::from(c.cores.max(1)),
                c.cores
            ),
        ));
        detail.push((
            "Free".into(),
            crate::output::human_bytes(i64::try_from(c.free_memory).unwrap_or(i64::MAX)),
        ));
        detail.push((
            "Sessions".into(),
            format!("{} of {} slots", c.agent_slots.in_use, c.agent_slots.total),
        ));
        detail.push((
            "Builds".into(),
            format!("{} of {} slots", c.build_slots.in_use, c.build_slots.total),
        ));
    }
    detail.push((
        "Takes work".into(),
        if r.accepting {
            "yes".into()
        } else {
            "no".into()
        },
    ));
    let ready: Vec<String> = r
        .instances
        .iter()
        .filter(|i| i.ready)
        .map(|i| match &i.models[..] {
            [] => i.name.clone(),
            [one] => format!("{} ({one})", i.name),
            [first, ..] => format!("{} ({first}, more)", i.name),
        })
        .collect();
    if !ready.is_empty() {
        detail.push(("Ready".into(), super::sync::printable(&ready.join(", "))));
    }
    for (j, i) in r.instances.iter().filter(|i| !i.ready).enumerate() {
        let said = match &i.fix {
            Some(fix) => format!("{}: {fix}", i.name),
            None => format!("{} ({})", i.name, i.state),
        };
        detail.push((
            if j == 0 {
                "Not ready".into()
            } else {
                String::new()
            },
            super::sync::printable(&said),
        ));
    }
    if let Some(u) = &r.auto_upgrade {
        detail.push((
            "Upgrades".into(),
            super::sync::printable(&gruntas_harness::sync::upgrades::line(u, now, tz)),
        ));
    } else if older_than_auto_upgrade(&r.version) {
        detail.push(("Upgrades".into(), OLDER_THAN_AUTO_UPGRADE.into()));
    }
    if !r.directories.is_empty() {
        let mut dirs: Vec<String> = r
            .directories
            .iter()
            .take(3)
            .map(|d| home_as_tilde(d))
            .collect();
        if r.directories.len() > 3 {
            dirs.push(format!("+ {} more", r.directories.len() - 3));
        }
        detail.push((
            "Directories".into(),
            super::sync::printable(&dirs.join(", ")),
        ));
    }
    for (j, line) in reach_lines(r).into_iter().enumerate() {
        detail.push((
            if j == 0 {
                "Can run".into()
            } else {
                String::new()
            },
            super::sync::printable(&line),
        ));
    }
    // R-CLU-24: who used its shared keys, and how much.
    for (j, line) in r
        .teammates
        .iter()
        .flat_map(|t| t.spend.iter().map(super::spend::line))
        .enumerate()
    {
        detail.push((
            if j == 0 {
                "Teammates".into()
            } else {
                String::new()
            },
            super::sync::printable(&line),
        ));
    }
    detail
}

/// A machine that joined and isn't seen, as every other machine lists it
/// (Onboarding A's D15): `shown` as it is listed, `name` as the person
/// finds it to run the fix there.
pub(super) fn silent_line(shown: &str, name: &str) -> String {
    format!("{shown}  not running · on {name}, run: gruntas")
}

/// The names `gruntas machines` shows `hosts` by (R-NAME-4, R-NAME-6):
/// each host's node kept first, so every other surface follows its
/// Tailscale name without reading every session; a record that could not
/// be refreshed said, the last good one shown.
fn hosts_named(
    ctx: &mut Ctx,
    k: &Keys,
    api: &Client,
    hosts: &[gruntas_harness::sync::hosts::Host],
    status: Option<&gruntas_harness::sync::tailscale::Status>,
) -> Named {
    if let Ok(home) = gruntas_api::home::dir(ctx.io.env) {
        machine_names::keep_nodes(&home, hosts);
    }
    let named = named_with(ctx, k, api, status);
    if let Some(e) = named
        .refused
        .as_ref()
        .filter(|_| ctx.format != crate::output::Format::Json)
    {
        let _ = writeln!(
            ctx.io.stderr,
            "gruntas: your machine names could not be refreshed, so the last ones this machine kept are shown: {}",
            super::sync::printable(&e.to_string())
        );
    }
    named
}

/// What a machine can run (FL12), and the clones gruntas made there for
/// tasks (FL21), a line each when it has any.
fn reach_lines(a: &gruntas_client::presence::Announcement) -> Vec<String> {
    let mut out = Vec::new();
    if !a.features.is_empty() {
        out.push(format!("can run: {}", a.features.join(", ")));
    }
    if !a.cloned.is_empty() {
        out.push(format!("cloned for tasks: {}", a.cloned.join(", ")));
    }
    out
}

/// The clusters a machine announces, by name (R-CLU-21).
fn cluster_names(a: &gruntas_client::presence::Announcement) -> Vec<String> {
    a.teammates.as_ref().map_or_else(Vec::new, |t| {
        t.clusters.iter().map(|c| c.cluster.clone()).collect()
    })
}

/// Why one of the person's own machines can't take their work, for
/// `gruntas_machines` (R-CLU-21): none for this machine, else offline, not
/// accepting, or what would make it ready for this repository.
fn own_reason(
    this_machine: bool,
    online: bool,
    a: Option<&gruntas_harness::sync::hosts::Announced>,
    ready: Option<&str>,
) -> Option<String> {
    if this_machine {
        return None;
    }
    let Some(a) = a else {
        return Some("not running: run gruntas there".into());
    };
    if !online {
        return Some("not running: run gruntas there".into());
    }
    if a.announcement.asleep {
        return Some("asleep".into());
    }
    if let Some(r) = a.announcement.not_accepting() {
        return Some(format!("not accepting work ({})", r.code()));
    }
    ready.filter(|r| *r != "ready").map(str::to_string)
}

/// Whether each host that is asleep can be woken, and if not why: none for
/// one that is awake (FL23).
fn wake_states(
    hosts: &[gruntas_harness::sync::hosts::Host],
    me: &str,
) -> Vec<Option<Result<(), gruntas_harness::sync::wake::Unwakeable>>> {
    let announcements: Vec<(&gruntas_client::presence::Announcement, bool)> = hosts
        .iter()
        .filter_map(|h| h.announced.as_ref())
        .map(|a| (&a.announcement, a.online))
        .collect();
    fn asleep(
        h: &gruntas_harness::sync::hosts::Host,
    ) -> Option<&gruntas_harness::sync::hosts::Announced> {
        h.announced.as_ref().filter(|a| a.announcement.asleep)
    }
    let here = if hosts.iter().any(|h| asleep(h).is_some()) {
        gruntas_harness::wake::subnets(&gruntas_harness::wake::System)
    } else {
        Vec::new()
    };
    hosts
        .iter()
        .map(|h| asleep(h).map(|a| wakeable(&a.announcement, &here, &announcements, me)))
        .collect()
}

/// Whether `a`, asleep, can be woken from `all`, the machines' announcements
/// and whether each is online, `me` (this machine's device) among them
/// (FL23): this machine's own subnets are `here`.
fn wakeable(
    a: &gruntas_client::presence::Announcement,
    here: &[String],
    all: &[(&gruntas_client::presence::Announcement, bool)],
    me: &str,
) -> Result<(), gruntas_harness::sync::wake::Unwakeable> {
    let peers: Vec<&gruntas_client::presence::Announcement> = all
        .iter()
        .filter(|(p, online)| *online && p.device != a.device && p.device != me)
        .map(|(p, _)| *p)
        .collect();
    gruntas_harness::sync::wake::route(a, here, &peers).map(|_| ())
}

/// The repository of the current directory, as the other machines name it
/// (its project's canonical origin, the resolver's) and as this clone has
/// its remote: none outside a clone, and for a local or unresolved one.
fn repository_here() -> Option<(String, String)> {
    gruntas_client::project::remote_url(std::path::Path::new("."))
}

/// A path on another machine with its home shown as `~`: `/home/<name>`,
/// `/Users/<name>` or `/root`, the homes gruntas's platforms make.
fn home_as_tilde(path: &str) -> String {
    let rest = |prefix: &str| {
        path.strip_prefix(prefix)
            .and_then(|r| match r.split_once('/') {
                Some((name, rest)) if !name.is_empty() => Some(format!("~/{rest}")),
                None if !r.is_empty() => Some("~".into()),
                _ => None,
            })
    };
    rest("/home/")
        .or_else(|| rest("/Users/"))
        .or_else(|| match path.strip_prefix("/root") {
            Some("") => Some("~".into()),
            Some(r) if r.starts_with('/') => Some(format!("~{r}")),
            _ => None,
        })
        .unwrap_or_else(|| path.to_string())
}

/// How long ago `at` (RFC 3339) was: `12m ago`; "a while ago" when it
/// does not read.
pub(super) fn ago(at: &str, now: jiff::Timestamp) -> String {
    let Ok(at) = at.parse::<jiff::Timestamp>() else {
        return "a while ago".into();
    };
    let s = now.as_second().saturating_sub(at.as_second()).max(0);
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

fn one(args: &[String], what: &str) -> Result<String, Error> {
    match args {
        [s] => Ok(s.clone()),
        _ => Err(fail(
            "bad_args",
            format!("gruntas {what} takes one session id"),
        )),
    }
}

/// What `gruntas sessions` adds to this machine's own list: this machine's name
/// on the device list, and the synced sessions it can open, newest first.
/// `None` when sync is not set up here, so nothing is asked of the registry;
/// `Err` is why the other machines' sessions could not be listed.
pub(super) fn listing(ctx: &Ctx) -> Option<Result<(String, Vec<SyncedRow>), String>> {
    let k = match keys(ctx) {
        Ok(k) => k,
        Err(e) if e.code() == "not_set_up" => return None,
        Err(e) => return Some(Err(e.fix())),
    };
    let run = || -> Result<(String, Vec<SyncedRow>), Error> {
        let api = signed(ctx, &k, "gruntas sessions")?;
        let (listed, _) = viewer::list(&api, &k.user, &k.chain)?;
        let name_of = |id: &str| {
            k.chain
                .devices()
                .iter()
                .find(|d| {
                    d.kind == gruntas_client::device_chain::Kind::Device && d.id().to_string() == id
                })
                .map(|d| super::sync::printable(&d.name))
        };
        let this = name_of(&k.device.to_string()).unwrap_or_else(|| "this machine".into());
        let mut rows: Vec<SyncedRow> = listed
            .iter()
            .map(|s| SyncedRow {
                id: s.id.clone(),
                title: s.index.title.clone(),
                cwd: s.index.cwd.clone(),
                updated_ms: i64::try_from(s.index.updated_ms).unwrap_or(i64::MAX),
                machine: s
                    .holder
                    .clone()
                    .or_else(|| s.index.host.as_ref().map(|h| h.device.clone()))
                    .and_then(|d| name_of(&d)),
                hosted: s.holder.is_some(),
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.updated_ms));
        Ok((this, rows))
    };
    Some(run().map_err(|e| e.fix()))
}

pub(super) fn sessions(ctx: &mut Ctx) -> Result<(), Error> {
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas sessions")?;
    let (listed, unreadable) = viewer::list(&api, &k.user, &k.chain)?;
    let rows: Vec<_> = listed.iter().map(|s| json!({"id": s.id, "title": s.index.title, "cwd": s.index.cwd, "updatedMs": s.index.updated_ms, "host": s.holder})).collect();
    if ctx.format == crate::output::Format::Json {
        return ctx.emit(&json!({"sessions": rows, "unreadable": unreadable}).to_string());
    }
    for s in &listed {
        let title = super::sync::printable(&s.index.title);
        let _ = writeln!(
            ctx.io.stdout,
            "{}  {}  {}",
            s.id,
            if s.holder.is_some() {
                "hosted"
            } else {
                "offline"
            },
            title
        );
    }
    if unreadable > 0 {
        let _ = writeln!(
            ctx.io.stdout,
            "{unreadable} synced session(s) do not open with the user keys this machine holds"
        );
    }
    Ok(())
}

pub(super) fn host_session(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let session = one(args, "server")?;
    // The daemon runs only sessions it has a log of. Asked for any other,
    // the bridge would take the session's lease in the registry and then
    // have nothing to follow: said here, before anything is written there.
    if !gruntas_harness::log::valid_id(&session) {
        return Err(fail(
            "bad_session",
            format!("{session:?} is not a session id, gruntas sessions lists this machine's"),
        ));
    }
    let session = local_log(ctx, &session)?;
    // Synced already by this machine's daemon (automatic sync): a second
    // bridge would only be refused the lease its first holds. Asked of a
    // daemon that runs; never one started for it.
    let bridged = gruntas_harness::daemon::status(ctx.io.env, super::VERSION)
        .ok()
        .flatten()
        .and_then(|s| s.bridged)
        .unwrap_or_default();
    if bridged.contains(&session) {
        let summary = format!(
            "session {session} is synced already by this machine's host daemon (automatic sync)"
        );
        return super::chain::say(
            ctx,
            json!({ "session": session, "synced": true, "by": "daemon" }),
            summary,
        );
    }
    let cwd = std::env::current_dir().map_err(|e| fail("no_cwd", e.to_string()))?;
    host_loop(ctx, &session, &cwd, None)
}

/// Hosts until the bridge ends, again from the top after a device's
/// removal; `handed` is the lease a handoff brought, for the first run.
fn host_loop(
    ctx: &mut Ctx,
    session: &str,
    cwd: &std::path::Path,
    mut handed: Option<gruntas_harness::sync::Handed>,
) -> Result<(), Error> {
    loop {
        match host_once(ctx, session, cwd, handed.take()) {
            // A device was removed while it ran: hosted again from the top,
            // so the new list is verified and its user key taken up.
            Err(e) if e.code() == "device_list_moved" => {
                let _ = writeln!(ctx.io.stderr, "{}", e.fix());
            }
            other => return other,
        }
    }
}

/// One run of the bridge, from the list's check to the bridge's end.
fn host_once(
    ctx: &mut Ctx,
    session: &str,
    cwd: &std::path::Path,
    handed: Option<gruntas_harness::sync::Handed>,
) -> Result<(), Error> {
    let spawn = super::host::spawner(ctx)?;
    let o = options(ctx, session, cwd, handed)?;
    gruntas_harness::sync::run_host(o, ctx.io.env, cwd, super::VERSION, &spawn)
}

/// A bridge's options for `session`, whose own directory is `cwd`: the
/// device list brought up to date first, then the keys it leaves current,
/// the signed registry client, the relay and the direct paths. What `gruntas
/// sync host` runs the bridge with, and what the host daemon's automatic
/// sync builds each of its bridges with (`host::serve`). May ask the
/// registry: never on the daemon's thread.
pub(super) fn options(
    ctx: &mut Ctx,
    session: &str,
    cwd: &std::path::Path,
    handed: Option<gruntas_harness::sync::Handed>,
) -> Result<host::Options, Error> {
    // The list first: a newer key it takes up is the one `keys` reads.
    current(ctx)?;
    let k = keys(ctx)?;
    let api = Arc::new(signed(ctx, &k, "gruntas server")?);
    let env = gruntas_api::relay_env(&api.base_url, ctx.io.env).to_string();
    let direct = direct(ctx, &api)?;
    Ok(host::Options {
        relay: relay(ctx, &api.base_url),
        env,
        api,
        device: k.device,
        signing: k.signing,
        keys: k.user,
        chain: k.chain,
        session: session.to_string(),
        title: String::new(),
        cwd: cwd.display().to_string(),
        sessions: gruntas_harness::log::sessions_dir(ctx.io.env)?,
        ttl: host::LEASE_TTL,
        keep: host::KEEP,
        direct,
        // Kept in the session's sealed index, for `gruntas machines`.
        tailnet: gruntas_harness::sync::tailscale::status(
            &gruntas_harness::sync::tailscale::socket(ctx.io.env),
        )
        .ok()
        .and_then(|s| s.tailnet()),
        handed,
        approval_wait: host::APPROVAL_WAIT,
        grant: None,
        // Its own list reader: the host daemon's supervisor puts its one
        // reader's slot here for each bridge it starts.
        stale: None,
        supervised: None,
    })
}

/// What the host daemon announces itself with (R-HOST-3): the keys the
/// list leaves current — with `fresh`, the list brought up to date from the
/// registry first, so a new user key is taken up — and the signed client.
/// May ask the registry: never on the daemon's thread.
pub(super) fn announcer(
    ctx: &mut Ctx,
    fresh: bool,
) -> Result<gruntas_harness::sync::announce::Announcer, Error> {
    if fresh {
        current(ctx)?;
    }
    let k = keys(ctx)?;
    let api = Arc::new(signed(ctx, &k, "automatic sync")?);
    Ok(gruntas_harness::sync::announce::Announcer {
        api,
        keys: k.user,
        chain: k.chain,
        device: k.device,
    })
}

/// This device's handle on the store's lists (central state D4): its keys
/// as the list leaves them current, its signed client, and the person's id
/// key, read or minted. Not set up here, or the registry unreachable, is
/// an error. Asks the registry: never on the daemon's thread.
pub(crate) fn shared_lists(
    ctx: &mut Ctx,
) -> Result<gruntas_harness::sync::shared_lists::Shared, Error> {
    ready(ctx)?;
    let k = keys(ctx)?;
    let api = Arc::new(signed(ctx, &k, "the store's lists")?);
    let signing = k.signing()?;
    let keys = gruntas_harness::sync::shared_lists::Keys {
        api,
        device: k.device,
        signing,
        keys: k.user,
        chain: k.chain,
    };
    gruntas_harness::sync::shared_lists::Shared::connect(keys).map_err(|why| {
        fail(
            "store_unreachable",
            format!("the store's lists could not be reached: {why}"),
        )
    })
}

/// The store's lists installed for this process (`gruntas decide`), so an
/// answer given here lands in the list record, not only in `lists.json`,
/// which the next change from the store would write over (central state
/// D4). Connected when first needed.
pub(super) fn install_store_lists(ctx: &Ctx) {
    let f = ctx.f.clone();
    gruntas_harness::sync::shared_lists::install(Box::new(move || {
        super::host::own_ctx(&f, shared_lists).map_err(|e| e.fix())
    }));
    // A shared project's lists and status lines go to its own store (the
    // projects spec, D28): opened when first needed, and kept a while.
    #[cfg(unix)]
    {
        let f = ctx.f.clone();
        gruntas_harness::sync::project_share::install(Box::new(move || {
            super::host::own_ctx(&f, project_opener).map_err(|e| e.fix())
        }));
    }
}

/// How this process opens its person's shared projects when it sees a
/// repository renamed, with the default flags, for a command that writes
/// to none (`install_store_lists` not called): a shared project's rename
/// is asked about, never taken as a personal one (D8).
#[cfg(unix)]
pub(crate) fn install_project_scopes() {
    gruntas_harness::sync::project_share::install_for_renames(Box::new(|| {
        super::host::own_ctx(&super::flags::Flags::default(), project_opener).map_err(|e| e.fix())
    }));
}

/// What this process opens its person's shared projects with: its keys,
/// its key's workspace, and its handle on the person's own lists.
#[cfg(unix)]
fn project_opener(
    ctx: &mut Ctx,
) -> Result<
    (
        gruntas_harness::sync::project_share::Opener,
        Arc<gruntas_harness::sync::shared_lists::Shared>,
    ),
    Error,
> {
    let personal = Arc::new(shared_lists(ctx)?);
    let h = super::people::held(ctx, "shared projects")?;
    let device_key = keystore(ctx)?
        .device()
        .map_err(|e| fail("keys_unreadable", e))?
        .ok_or_else(|| crate::output::errors::not_set_up("This machine holds no sync keys yet"))?;
    let lists = gruntas_harness::daemon::dir(ctx.io.env).ok();
    let o = gruntas_harness::sync::project_share::Opener {
        lists,
        api: h.client,
        chain: h.chain,
        keys: h.keys,
        epoch: h.epoch,
        device: h.device,
        device_key,
        signing: h.signing,
        user: h.user,
        home: h.home,
        workspace: h.workspace,
        workspace_name: h.workspace_name,
    };
    Ok((o, personal))
}

/// This machine's handle on the store's lists, for a reader outside the
/// daemon (gruntas_lists): none when sync is not set up here or the
/// registry is not reached.
pub(crate) fn store_lists() -> Option<gruntas_harness::sync::shared_lists::Shared> {
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        shared_lists(ctx).ok()
    })
}

/// The `Placer` gruntas-mcp's delegation places by (R-ALLOC-11), made on
/// the first call that asks and then kept, so its placements of the last 30
/// seconds count: none when sync is not set up here. When `local`, its
/// `Placer` also runs a
/// task that stays on this machine, as a child in a worktree
/// (`delegate::run_local`), since it has no agent of its own to run it.
pub(super) fn source(
    f: &super::flags::Flags,
    local: bool,
) -> gruntas_harness::sync::placement::PlacerSource {
    use gruntas_harness::sync::placement::Placer;
    // Built at most once, off the lock; a machine with no sync set up is
    // remembered too, so its calls read nothing again.
    let cell: Arc<std::sync::Mutex<Option<Option<Arc<Placer>>>>> = Arc::default();
    let f = f.clone();
    Arc::new(move || {
        if let Some(known) = cell.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return known;
        }
        let built = made(&f, local);
        cell.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(built)
            .clone()
    })
}

/// A `Placer` over this machine's registry client, or none when sync is not
/// set up here.
fn made(
    f: &super::flags::Flags,
    local: bool,
) -> Option<Arc<gruntas_harness::sync::placement::Placer>> {
    use gruntas_harness::sync::{
        fleet::Registry as Fleet,
        placement::{Placer, Timing},
    };
    let (announcer, signing) = super::host::own_ctx(f, |ctx| {
        ready(ctx)
            .ok()
            .and_then(|()| Some((announcer(ctx, false).ok()?, keys(ctx).ok()?.signing)))
    })?;
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let config = super::prompt::config_json().ok()?;
    let registry = gruntas_harness::instances::Registry::resolve(
        &super::prompt::instances_from(&config).ok()?,
        &env,
    );
    let stop_flags = f.clone();
    let mut fleet = Fleet::new(announcer)
        .with_signing(signing)
        .with_stop(Box::new(move |child| {
            super::host::own_ctx(&stop_flags, |ctx| interrupt(ctx, child))
        }));
    if let (Some(builds), Some(agents)) = (registry.builds.pool.clone(), registry.agents.clone()) {
        fleet = fleet.with_pools(builds, agents);
    }
    fleet = fleet.with_builds(registry.builds.clone());
    if local {
        fleet = fleet
            .with_local(super::delegate::run_local())
            .with_resolver(super::delegate::resolver(registry, f.clone()));
    }
    Some(Placer::with(Box::new(fleet), Timing::from_env()))
}

/// Interrupts the turn `session` is running, as a viewer does.
fn interrupt(ctx: &mut Ctx, session: &str) -> Result<(), String> {
    let k = keys(ctx).map_err(|e| e.fix())?;
    let api = signed(ctx, &k, "gruntas sessions").map_err(|e| e.fix())?;
    let env = gruntas_api::relay_env(&api.base_url, ctx.io.env).to_string();
    let relay = relay(ctx, &api.base_url);
    let o = gruntas_harness::sync::viewer::Options {
        relay,
        env,
        api: Arc::new(api),
        device: k.device,
        signing: k.signing,
        keys: k.user,
        chain: k.chain,
        session: session.to_string(),
        known: None,
        addrs: None,
    };
    gruntas_harness::sync::interrupt(o, std::time::Duration::from_secs(10))
}

/// Whether sync is set up here, as the host daemon's automatic sync asks
/// before each bridge: this machine's device key, the person's user key and
/// a verified device list kept, and a key to the workspace. File reads
/// only — never the registry — so a machine that does not sync makes no
/// network call at all (R-SYNC-1).
pub(super) fn ready(ctx: &Ctx) -> Result<(), Error> {
    let ks = keystore(ctx)?;
    let unreadable = |e: String| fail("keys_unreadable", e);
    if ks.device().map_err(unreadable)?.is_none()
        || ks.user_keys().map_err(unreadable)?.is_none()
        || ks.device_list().map_err(unreadable)?.is_none()
    {
        return Err(super::chain::not_set_up());
    }
    keyed_client(ctx, "automatic sync").map(|_| ())
}

/// The id of the log this machine keeps for `session`: the id itself, or —
/// for the id `gruntas sessions` listed a session under before its row took
/// its log's id — the log id gruntas.db binds it to.
fn local_log(ctx: &Ctx, session: &str) -> Result<String, Error> {
    let dir = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    let has_log = |id: &str| {
        dir.join(id)
            .join(gruntas_harness::log::EVENTS_FILE)
            .is_file()
    };
    if has_log(session) {
        return Ok(session.to_string());
    }
    log_id_for(ctx, session).filter(|id| has_log(id)).ok_or_else(|| {
        fail("no_session", format!("this machine has no session {session} to host: start one here (gruntas, or gruntas -p \"...\"), then gruntas server start; gruntas sessions lists this machine's"))
    })
}

/// The log id of the native session gruntas.db stores under `id`: a session
/// stored before its row took its log's id is listed under the other one.
/// None for anything else, a store that cannot be read included — never a
/// new gruntas.db made just to look.
fn log_id_for(ctx: &Ctx, id: &str) -> Option<String> {
    if !gruntas_store::db_path(ctx.io.env).ok()?.is_file() {
        return None;
    }
    let conn = super::sessions::open_store(ctx).ok()?;
    gruntas_store::foreign_session_id(&conn, id, gruntas_harness::project::HARNESS)
        .ok()
        .flatten()
}

/// `gruntas sync take <session>` (R-HAND-1, R-HAND-5, R-INST-5, R-CRED-1):
/// the session moved here from the machine hosting it, run from a clone of
/// its repository. Nothing moves until this machine has shown it can run
/// the session — its instance here by name, signed in, its model reachable,
/// a backend's repository trusted — so a refusal leaves it on its host.
///
/// `--from-log` continues it here instead, for a session whose host is
/// asleep (central state D18): with no host to bundle its uncommitted
/// work, it goes on from its synced log and the repository's pushed
/// commits, and its uncommitted work stays on the sleeping machine.
pub(super) fn take(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    use gruntas_harness::sync::{handoff, store};
    let from_log = ctx.f.from_log;
    let session = one(args, "sessions take")?;
    if !gruntas_harness::log::valid_id(&session) {
        return Err(fail(
            "bad_session",
            format!("{session:?} is not a session id, gruntas sessions lists them"),
        ));
    }
    let cwd = std::env::current_dir().map_err(|e| fail("no_cwd", e.to_string()))?;
    current(ctx)?;
    let k = keys(ctx)?;
    let api = Arc::new(signed(ctx, &k, "gruntas sessions take")?);
    let me = k.device.to_string();
    let read_log = |api: &Client| -> Result<Vec<serde_json::Value>, Error> {
        let s = api.show_sync_session(&session).map_err(|e| if e.status == 404 { fail("no_session", format!("the registry holds no synced session {session}: gruntas sessions lists them")) } else { e })?;
        let key = store::open_session_key(
            &s,
            &session,
            &k.user,
            &k.chain,
            gruntas_client::session_record::Signer::EverHeld,
        )
        .map_err(|e| fail("sync_failed", e))?;
        let index = store::open_index(&key, &session, &s.sealed_index)
            .map_err(|e| fail("sync_failed", e))?;
        Ok(store::attach(api, &key, &session, index, None)
            .map_err(|e| fail("sync_failed", e))?
            .events)
    };
    match api.show_sync_session(&session).ok().and_then(|s| s.lease) {
        Some(l) if l.device == me => {
            return Err(fail(
                "already_here",
                format!("this machine hosts session {session} already"),
            ));
        }
        Some(_) if from_log => {
            return Err(fail(
                "host_awake",
                format!(
                    "session {session} has a host that is up, so it can hand its uncommitted work over: gruntas sessions take {session} without --from-log"
                ),
            ));
        }
        Some(_) => {}
        None if from_log => return continue_from_log(ctx, &session, &cwd, &api, read_log(&api)?),
        None => {
            return Err(fail(
                "no_host",
                format!(
                    "session {session} has no host right now, so there is no live work to move; gruntas server start on the machine that has it, then take it again. Or run gruntas sessions take {session} --from-log to continue it here from its synced log and pushed commits, leaving its uncommitted work where it was"
                ),
            ));
        }
    }
    let events = read_log(&api)?;
    let home = ready_here(ctx, &session, &events, &cwd)?;
    let sessions = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    handoff::check_local_log(&sessions, &session, &events)
        .map_err(|e| fail("handoff_refused", e))?;

    // The host checkpoints, ships the bundle and hands the lease over.
    let env = gruntas_api::relay_env(&api.base_url, ctx.io.env).to_string();
    let v = keys(ctx)?;
    let o = viewer::Options {
        relay: relay(ctx, &api.base_url),
        env,
        api: api.clone(),
        device: v.device,
        signing: v.signing,
        keys: v.user,
        chain: v.chain,
        session: session.clone(),
        known: None,
        addrs: None,
    };
    let _ = writeln!(
        ctx.io.stderr,
        "gruntas: asking the session's host to hand it over…"
    );
    let handed = match gruntas_harness::sync::ask_handoff(o, std::time::Duration::from_secs(300)) {
        Ok(h) => h,
        // The host may have handed the lease over with an answer that never
        // came: said as it is, not as a refusal.
        Err(e)
            if api
                .show_sync_session(&session)
                .ok()
                .and_then(|s| s.lease)
                .is_some_and(|l| l.device == me) =>
        {
            return Err(fail(
                "handoff_lost",
                format!(
                    "the host handed session {session} to this machine, but its answer did not arrive ({e}); the lease lapses in a minute: then gruntas server start on the machine whose work it is"
                ),
            ));
        }
        // This machine is over its machine limit: the host said why, and
        // the session stays there (R-SYNC-17).
        Err(e) if e.starts_with(host::MOVE_REFUSED) => return Err(fail("sync_machine_limit", e)),
        Err(e) => return Err(fail("handoff_refused", e)),
    };
    // Room to apply the work before the bridge renews it: the handed
    // lease's TTL is the bridge's minute.
    let _ = api.renew_lease(
        &session,
        &me,
        &handed.token,
        600,
        gruntas_api::relay_env(&api.base_url, ctx.io.env),
    );

    // The lease is this machine's now: anything failing from here gives it
    // back, so the session can be hosted again.
    let give_back = |e: Error| {
        let _ = api.release_lease(&session, &handed.token);
        e
    };
    let key = handoff::key_from_hex(&handed.key).ok_or_else(|| {
        give_back(fail(
            "handoff_failed",
            "the host sent no key this gruntas reads",
        ))
    })?;
    let sealed = api.read_transport(&handed.transport).map_err(give_back)?;
    let plain = gruntas_client::e2e::open_transport(
        &sealed,
        &gruntas_harness::daemon::ws::uuid(&session),
        &key,
    )
    .map_err(|e| give_back(fail("handoff_failed", e.to_string())))?;
    let bundle = handoff::Bundle::decode(&plain, &session)
        .map_err(|e| give_back(fail("handoff_failed", e)))?;
    let root = gruntas_api::home::worktrees_root(ctx.io.env).ok_or_else(|| {
        give_back(fail(
            "no_home",
            "gruntas found no home directory to make worktrees under: set HOME or XDG_DATA_HOME",
        ))
    })?;
    let applied = handoff::apply(&bundle, &cwd, &root).map_err(|e| {
        give_back(fail(
            "handoff_failed",
            format!("{e}: the session's lease was given back; host it again where it was"),
        ))
    })?;
    let _ = api.spend_transport(&handed.transport);
    // And past here the worktree goes too.
    let undo = |e: Error| {
        let _ = gruntas_harness::worktree::discard(&applied.worktree);
        give_back(e)
    };
    if let Some(home) = &home {
        handoff::place_transcript(&bundle, home, &applied.cwd)
            .map_err(|e| undo(fail("handoff_failed", e)))?;
        // The worktree is this repository's, which a backend may run in.
        let trusted = gruntas_harness::trust::Store::new(
            Some(
                super::providers::gruntas_dir()
                    .map_err(undo)?
                    .join(gruntas_harness::trust::FILE),
            ),
            Some(ctx.env("HOME"))
                .filter(|h| !h.is_empty())
                .map(Into::into),
        );
        let _ = trusted.trust(&gruntas_harness::trust::root(&applied.cwd));
    }
    // The log as the host left it, checkpoint and all.
    let events = read_log(&api).map_err(undo)?;
    // The images its turns name, before the log is written back: a session
    // is never left here to start a turn without them.
    let s = api.show_sync_session(&session).map_err(undo)?;
    let skeys = store::open_session_key(
        &s,
        &session,
        &k.user,
        &k.chain,
        gruntas_client::session_record::Signer::EverHeld,
    )
    .map_err(|e| undo(fail("sync_failed", e)))?;
    handoff::fetch_images(&api, &skeys, &session, &sessions.join(&session), &events)
        .map_err(|e| undo(fail("handoff_failed", e)))?;
    handoff::restore_log(
        &sessions,
        &session,
        &events,
        &applied.cwd,
        &me,
        &handed.from_device,
    )
    .map_err(|e| undo(fail("handoff_failed", e)))?;
    // Its start, `moved_line`, is what the host daemon's watcher of a take
    // another device asked for reads as moved.
    let _ = writeln!(
        ctx.io.stderr,
        "{}, working in {} (branch {}); hosting it until interrupted",
        gruntas_harness::sync::commands::moved_line(&session),
        applied.cwd.display(),
        applied.worktree.branch()
    );
    let _held = applied.held;
    host_loop(ctx, &session, &applied.cwd, Some(handed))
}

/// `gruntas sync take --from-log` (central state D18): the session, whose
/// host is asleep, continued here from its synced log in a fresh worktree
/// of this clone at its pushed commits (`origin/HEAD` once fetched, else
/// `HEAD`), then hosted. Its uncommitted work stays on the sleeping
/// machine. The session keeps its id, so a list it holds follows it
/// (D16): this machine's daemon rules on it from now on.
fn continue_from_log(
    ctx: &mut Ctx,
    session: &str,
    cwd: &std::path::Path,
    api: &Client,
    events: Vec<serde_json::Value>,
) -> Result<(), Error> {
    use gruntas_harness::sync::handoff;
    let home = ready_here(ctx, session, &events, cwd)?;
    let sessions = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    handoff::check_local_log(&sessions, session, &events)
        .map_err(|e| fail("handoff_refused", e))?;
    let git = |args: &[&str]| {
        gruntas_api::git::command(cwd)
            .ok()
            .and_then(|mut c| c.args(args).output().ok())
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let _ = git(&["fetch", "--quiet", "origin"]);
    let base = git(&["rev-parse", "--verify", "--quiet", "origin/HEAD^{commit}"])
        .or_else(|| git(&["rev-parse", "--verify", "HEAD^{commit}"]))
        .ok_or_else(|| {
            fail(
                "handoff_failed",
                format!(
                    "{} is not a clone with a commit to continue session {session} from",
                    cwd.display()
                ),
            )
        })?;
    // The machine it last ran on, as its index names it: what the moved
    // line says it came from.
    let k = keys(ctx)?;
    let from = api
        .show_sync_session(session)
        .ok()
        .and_then(|s| {
            let key = gruntas_harness::sync::store::open_session_key(
                &s,
                session,
                &k.user,
                &k.chain,
                gruntas_client::session_record::Signer::EverHeld,
            )
            .ok()?;
            gruntas_harness::sync::store::open_index(&key, session, &s.sealed_index).ok()
        })
        .and_then(|i| i.host.map(|h| h.device))
        .unwrap_or_default();
    let bundle = handoff::Bundle {
        v: handoff::BUNDLE_V1,
        session: session.to_string(),
        base,
        subdir: String::new(),
        diff: Vec::new(),
        untracked: Vec::new(),
        transcript: None,
        commits: Vec::new(),
        prompt: String::new(),
        trust: None,
    };
    let root = gruntas_api::home::worktrees_root(ctx.io.env).ok_or_else(|| {
        fail(
            "no_home",
            "gruntas found no home directory to make worktrees under: set HOME or XDG_DATA_HOME",
        )
    })?;
    let applied = handoff::apply(&bundle, cwd, &root).map_err(|e| fail("handoff_failed", e))?;
    let undo = |e: Error| {
        let _ = gruntas_harness::worktree::discard(&applied.worktree);
        e
    };
    if let Some(home) = &home {
        handoff::place_transcript(&bundle, home, &applied.cwd)
            .map_err(|e| undo(fail("handoff_failed", e)))?;
    }
    let me = k.device.to_string();
    handoff::restore_log(&sessions, session, &events, &applied.cwd, &me, &from)
        .map_err(|e| undo(fail("handoff_failed", e)))?;
    let _ = writeln!(
        ctx.io.stderr,
        "{}, working in {} (branch {}) from its synced log; uncommitted work on its last machine stays there; hosting it until interrupted",
        gruntas_harness::sync::commands::moved_line(session),
        applied.cwd.display(),
        applied.worktree.branch()
    );
    let _held = applied.held;
    host_loop(ctx, session, &applied.cwd, None)
}

/// Whether the session can run here (R-INST-5, R-CRED-1): the instance its
/// next turn runs on, by name, ready — signed in, its key set, its vendor's
/// login good — and for a backend this repository trusted. The backend's
/// config directory, where its transcript goes; None for a session that
/// has run no turn yet. A native instance is refused (D4).
fn ready_here(
    ctx: &Ctx,
    session: &str,
    events: &[serde_json::Value],
    cwd: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, Error> {
    use gruntas_harness::{readiness, trust};
    let Some(name) = gruntas_harness::sync::handoff::last_instance(events) else {
        return Ok(None);
    };
    let stays = "the session stays where it is";
    let config = super::prompt::config_json()?;
    let registry = gruntas_harness::instances::Registry::resolve(
        &super::prompt::instances_from(&config)?,
        &gruntas_api::home::process_env,
    );
    let inst = registry.get(&name).map_err(|_| fail("instance_missing", format!("session {session} runs on the {name} instance, which this machine does not have: {stays}; connect it here under the same name with gruntas connect, then take it again")))?;
    // D4: a session on an instance gruntas would run itself goes nowhere.
    if inst.backend.is_none() {
        return Err(fail(
            "removed_provider",
            gruntas_harness::connect::NO_DIRECT_MODELS,
        ));
    }
    let creds = super::providers::credentials_path()?;
    let probe = readiness::Probe {
        dir: cwd.to_path_buf(),
        within: std::time::Duration::from_secs(20),
    };
    if let Some(e) = readiness::check(inst, &creds, &probe).refusal(inst) {
        return Err(fail(&e.code, format!("{}: {stays}", e.message)));
    }
    let Some(b) = &inst.backend else {
        return Ok(None);
    };
    let store = trust::Store::new(
        Some(super::providers::gruntas_dir()?.join(trust::FILE)),
        Some(ctx.env("HOME"))
            .filter(|h| !h.is_empty())
            .map(Into::into),
    );
    let root = trust::root(cwd);
    if !store.trusts(&root) {
        return Err(fail(
            "untrusted_directory",
            format!(
                "{} is not a repository you have trusted, and the session runs on {}, which runs what a repository configures: {stays}; run gruntas trust there, then take it again",
                root.display(),
                inst.vendor
            ),
        ));
    }
    Ok(b.home.clone())
}

pub(super) fn attach(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let session = one(args, "sessions attach")?;
    current(ctx)?;
    let k = keys(ctx)?;
    let api = Arc::new(signed(ctx, &k, "gruntas sessions attach")?);
    let env = gruntas_api::relay_env(&api.base_url, ctx.io.env).to_string();
    let o = viewer::Options {
        relay: relay(ctx, &api.base_url),
        env,
        api,
        device: k.device,
        signing: k.signing,
        keys: k.user,
        chain: k.chain,
        session: session.clone(),
        known: None,
        addrs: None,
    };
    gruntas_harness::sync::run_attach(o, &mut *ctx.io.stdout).map_err(|e| fail("sync_failed", e))
}

/// How many times `sync new` sends its start again after a transport
/// failure, the same id with the same bytes: the registry answers a repeat
/// 200, and the host runs an id once.
const SEND_RETRIES: u32 = 3;
/// How long `sync new` waits for the host's answer, asking every
/// `ANSWER_EVERY`: a host sees a command within one 10 s refresh.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const ANSWER_EVERY: std::time::Duration = std::time::Duration::from_millis(500);
/// How long a started session has to reach the registry, which its host's
/// automatic sync takes it up to at its first turn.
const APPEAR_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// `gruntas sync new --host <name> --cwd <dir> [--model <instance>/<id>]
/// "<prompt>"` (R-HOST-4): another machine of the person's asked to start a
/// session, then followed as `gruntas sync attach` follows one. A host that
/// is offline, a directory it did not announce and a model it has no ready
/// instance for are refused here, from its announcement, before anything is
/// sent; the host checks again, and its own refusal is said the same way.
/// The permission mode is the host's (`--permission-mode` is refused).
pub(super) fn new_session(ctx: &mut Ctx, args: &[String], form: &str) -> Result<(), Error> {
    use gruntas_client::host_command::{self, HostAnswer, HostCommand};
    let prompt = args.join(" ");
    let on = if form == "sync new" { "--host" } else { "--on" };
    let example = format!("e.g. gruntas {form} {on} desktop --cwd ~/code/app \"fix the tests\"");
    if prompt.trim().is_empty() {
        return Err(fail(
            "bad_args",
            format!("gruntas {form} takes the session's first prompt: {example}"),
        ));
    }
    let (asked, dir) = (ctx.f.host.trim().to_string(), ctx.f.cwd.trim().to_string());
    if asked.is_empty() {
        return Err(fail(
            "bad_args",
            format!(
                "gruntas {form} needs {on}, the machine to start the session on (gruntas machines lists yours): {example}"
            ),
        ));
    }
    // A cluster's machine (R-CLU-16): placed from this working tree as
    // `gruntas -p --on` places it, a teammate's shared machine included.
    if form == "sessions new" && asked.starts_with("cluster:") {
        if !dir.is_empty() {
            return Err(fail(
                "bad_flag",
                "--on cluster:… runs it from this working tree, which travels with it: leave out --cwd",
            ));
        }
        return super::placed::run(ctx, &prompt, None, None);
    }
    if dir.is_empty() {
        return Err(fail(
            "bad_args",
            format!(
                "gruntas {form} needs --cwd, the directory there to start it in (gruntas machines lists what each machine offers): {example}"
            ),
        ));
    }
    let here = std::env::current_dir().map_err(|e| fail("no_cwd", e.to_string()))?;
    let cwd = absolute(&dir, &ctx.env("HOME"), &here)?;
    current(ctx)?;
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas sessions new")?;
    let host = find_host(&k.chain, &named(ctx, &k, &api), &asked)?;
    let (to, name, now) = (host.id(), host.name.clone(), jiff::Timestamp::now());
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    let announced = match presences
        .into_iter()
        .find(|p| p.device.eq_ignore_ascii_case(&to.to_string()))
    {
        None => None,
        Some(p) => match gruntas_client::presence::open(&p.sealed, &to, &k.user, &k.chain) {
            Ok(announcement) => Some(gruntas_harness::sync::hosts::Announced {
                online: p.online,
                updated_at: p.updated_at,
                announcement,
            }),
            // Offline is what matters then, whatever its last words were
            // sealed under.
            Err(_) if !p.online => {
                return Err(offline(
                    &name,
                    &format!("last seen {}", ago(&p.updated_at, now)),
                ));
            }
            Err(e) => {
                return Err(fail(
                    "host_unreadable",
                    format!(
                        "{name}'s announcement does not open on this machine ({e}): gruntas machines here, and on {name}, checks each one's keys"
                    ),
                ));
            }
        },
    };
    let model = startable(&name, announced.as_ref(), &cwd, &ctx.f.model, now)?;

    let id = command_id();
    let start = HostCommand::Start {
        cwd,
        model,
        prompt,
        sending_session: None,
    };
    let sealed =
        host_command::seal_command(&start, &id, &k.device, &to, &k.user, k.chain.generation())
            .map_err(|e| {
                // Only the two bounds say how long; anything else is the seal's own.
                let long = e.starts_with("the prompt is") || e.starts_with("the command seals to");
                fail(
                    if long {
                        "prompt_too_long"
                    } else {
                        "seal_failed"
                    },
                    e,
                )
            })?;
    let mut tries = 0;
    loop {
        match api.send_host_command(&to.to_string(), &id, &sealed) {
            Ok(_) => break,
            Err(e) if unreachable(&e) && tries < SEND_RETRIES => {
                tries += 1;
                std::thread::sleep(ANSWER_EVERY * tries);
            }
            // The last try may have landed with its answer lost.
            Err(e) if unreachable(&e) => {
                return Err(fail(
                    &e.code(),
                    format!(
                        "the start could not be sent to {name} ({}): it may still have reached it and start the session; gruntas sessions will list it",
                        e.code()
                    ),
                ));
            }
            Err(e) => return Err(e),
        }
    }
    let _ = writeln!(
        ctx.io.stderr,
        "gruntas: asked {} to start the session, waiting for it (up to 10 s)…",
        super::sync::printable(&name)
    );
    let deadline = std::time::Instant::now() + ANSWER_WAIT;
    let answer = loop {
        match api.host_command(&to.to_string(), &id) {
            Ok(s) if s.answered => {
                let Some(sealed) = s.answer else {
                    return Err(fail(
                        "bad_answer",
                        format!("{name} answered with nothing this gruntas reads"),
                    ));
                };
                break host_command::open_answer(&sealed, &id, &to, &k.device, &k.user, &k.chain)
                    .map_err(|e| fail("bad_answer", e))?;
            }
            Ok(_) => {}
            Err(e) if unreachable(&e) => {}
            Err(e) => return Err(e),
        }
        if std::time::Instant::now() >= deadline {
            return Err(fail(
                "host_silent",
                format!(
                    "{name} didn't answer within 30 s: it may still start the session; gruntas sessions will list it"
                ),
            ));
        }
        std::thread::sleep(ANSWER_EVERY);
    };
    let session = match answer {
        HostAnswer::Started { session_id } if gruntas_harness::log::valid_id(&session_id) => {
            session_id
        }
        HostAnswer::Started { session_id } => {
            return Err(fail(
                "bad_answer",
                format!("{name} started a session under {session_id:?}, which is not a session id"),
            ));
        }
        HostAnswer::Taken { .. } => {
            return Err(fail(
                "bad_answer",
                format!("{name} answered the start as a move"),
            ));
        }
        HostAnswer::Logins { .. }
        | HostAnswer::Pong { .. }
        | HostAnswer::Recorded
        | HostAnswer::Page(_)
        | HostAnswer::Changes(_)
        | HostAnswer::Delivered { .. }
        | HostAnswer::Lists(_)
        | HostAnswer::Decided(_)
        | HostAnswer::Repository(_)
        | HostAnswer::Ledger(_)
        | HostAnswer::Reply(_)
        | HostAnswer::Lowered { .. }
        | HostAnswer::Ring(_)
        | HostAnswer::Shown { .. }
        | HostAnswer::Woke { .. }
        | HostAnswer::AddEnded { .. }
        | HostAnswer::Directed(_) => {
            return Err(fail(
                "bad_answer",
                format!("{name} answered the start as another command"),
            ));
        }
        // The host's words, sealed under a key every device of the person's
        // holds: said as text, under a code only of its own shape.
        HostAnswer::Refused { code, message } => {
            return Err(fail(refusal_code(&code), super::sync::printable(&message)));
        }
    };
    // Its host's automatic sync takes it up to the registry at its first
    // turn: a second or two.
    let deadline = std::time::Instant::now() + APPEAR_WAIT;
    loop {
        match api.show_sync_session(&session) {
            Ok(_) => break,
            Err(e)
                if (e.status == 404 || unreachable(&e)) && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(ANSWER_EVERY)
            }
            Err(e) if e.status == 404 => {
                return Err(fail(
                    "no_session",
                    format!(
                        "{name} started session {session}, but it has not reached the registry within 10 s: gruntas sessions attach {session} follows it once it does"
                    ),
                ));
            }
            Err(e) => return Err(e),
        }
    }
    let _ = writeln!(
        ctx.io.stderr,
        "gruntas: {} started session {session}; following it",
        super::sync::printable(&name)
    );
    attach(ctx, &[session])
}

/// A host's refusal code as it is reported, which picks the exit code: one
/// of gruntas's own shape, else `host_refused`.
fn refusal_code(code: &str) -> &str {
    let ours = !code.is_empty()
        && code.len() <= gruntas_client::host_command::MAX_CODE
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ours { code } else { "host_refused" }
}

/// The machine `asked` names: as the person's machine names resolve it
/// (the machine names spec, D8, R-NAME-5) — its handle, an alias, its
/// chain name or its Tailscale default — or by 8 or more hex characters
/// its device id starts with. The recovery kit is no machine. None
/// answering is D8's refusal, listing what they answer to.
pub(super) fn find_host<'a>(
    chain: &'a Chain,
    named: &Named,
    asked: &str,
) -> Result<&'a gruntas_client::device_chain::Device, Error> {
    find_device(chain, named, asked)?.ok_or_else(|| match named.resolve(asked) {
        Err(e) => fail("no_host", super::sync::printable(&e.to_string())),
        Ok(_) => fail(
            "no_host",
            format!(
                "no machine named '{}': gruntas machines lists yours",
                super::sync::printable(asked)
            ),
        ),
    })
}

/// The machine `asked` names, as `find_host`; None when none does. Two
/// machines answering to it is D8's refusal, naming both.
pub(super) fn find_device<'a>(
    chain: &'a Chain,
    named: &Named,
    asked: &str,
) -> Result<Option<&'a gruntas_client::device_chain::Device>, Error> {
    let machines = || {
        chain
            .devices()
            .iter()
            .filter(|d| d.kind == gruntas_client::device_chain::Kind::Device)
    };
    match named.resolve(asked) {
        Ok(m) => return Ok(machines().find(|d| d.id().to_string() == m.device)),
        Err(e @ ResolveError::Ambiguous { .. }) => {
            return Err(fail(e.code(), super::sync::printable(&e.to_string())));
        }
        Err(_) => {}
    }
    let lower = asked.trim().to_lowercase();
    let by_id = lower.len() >= 8 && lower.chars().all(|c| c.is_ascii_hexdigit());
    let found: Vec<_> = machines()
        .filter(|d| by_id && d.id().to_string().starts_with(&lower))
        .collect();
    match found[..] {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => Err(fail(
            "ambiguous_host",
            format!(
                "'{}' starts more than one machine's id: give more of it",
                super::sync::printable(asked)
            ),
        )),
    }
}

/// The person's machine names over their machines (R-NAME-4, R-NAME-5):
/// the record refreshed through `api`, else the last good one kept, the
/// Tailscale defaults live where this machine's Tailscale finds them.
pub(super) fn named(ctx: &Ctx, k: &Keys, api: &Client) -> Named {
    use gruntas_harness::sync::tailscale;
    let status = tailscale::status(&tailscale::socket(ctx.io.env))
        .ok()
        .filter(|s| s.running());
    named_with(ctx, k, api, status.as_ref())
}

/// `named`, with this machine's Tailscale status read already.
fn named_with(
    ctx: &Ctx,
    k: &Keys,
    api: &Client,
    status: Option<&gruntas_harness::sync::tailscale::Status>,
) -> Named {
    let me = k.device.to_string();
    match (gruntas_api::home::dir(ctx.io.env), api.user_id()) {
        (Ok(home), Ok(user)) => Named::read(
            &gruntas_harness::sync::records::Registry(api),
            &user,
            &k.user,
            &k.chain,
            &me,
            &home,
            status,
        ),
        // No home, or the person not known: the chain's names alone.
        (home, _) => Named::new(
            Default::default(),
            machine_names::roster_of(
                &k.chain,
                &me,
                &home
                    .map(|h| machine_names::kept_nodes(&h))
                    .unwrap_or_default(),
                status,
            ),
        ),
    }
}

/// Whether `name`, as it `announced` itself, can start a session in `cwd`
/// on `model` (`<instance>/<id>`, or empty for its first ready instance's
/// first model): online, the directory one it offers, the instance there
/// and ready. The model it would run on, or the refusal.
fn startable(
    name: &str,
    announced: Option<&gruntas_harness::sync::hosts::Announced>,
    cwd: &str,
    model: &str,
    now: jiff::Timestamp,
) -> Result<gruntas_harness::protocol::ModelRef, Error> {
    use gruntas_harness::protocol::ModelRef;
    let shown = super::sync::printable(name);
    let a = match announced {
        Some(a) if a.online => &a.announcement,
        _ => {
            return Err(offline(
                name,
                &announced.map_or_else(
                    || "not announced".to_string(),
                    |a| format!("last seen {}", ago(&a.updated_at, now)),
                ),
            ));
        }
    };
    if !a.directories.iter().any(|d| d == cwd) {
        let offers = if a.directories.is_empty() {
            "none yet: run gruntas trust in a repository there".to_string()
        } else {
            a.directories.join(", ")
        };
        return Err(fail(
            "directory_not_offered",
            super::sync::printable(&format!(
                "{shown} does not offer {cwd}; it offers: {offers}"
            )),
        ));
    }
    let model = model.trim();
    if model.is_empty() {
        let ready: Vec<_> = a.instances.iter().filter(|i| i.ready).collect();
        if let Some((i, m)) = ready.iter().find_map(|i| i.models.first().map(|m| (i, m))) {
            return Ok(ModelRef {
                instance: i.name.clone(),
                model: m.clone(),
            });
        }
        if !ready.is_empty() {
            return Err(fail(
                "no_ready_model",
                format!(
                    "{shown} announces no model for its ready instances: name one with --model <instance>/<id>"
                ),
            ));
        }
        let fixes: Vec<String> = a
            .instances
            .iter()
            .map(|i| {
                format!(
                    "{}: {}",
                    i.name,
                    i.fix.clone().unwrap_or_else(|| i.state.clone())
                )
            })
            .collect();
        let fixes = if fixes.is_empty() {
            "it has no instance: connect one there with gruntas connect".to_string()
        } else {
            fixes.join("; ")
        };
        return Err(fail(
            "no_ready_model",
            super::sync::printable(&format!("{shown} has no ready model: {fixes}")),
        ));
    }
    let Some((instance, id)) = model
        .split_once('/')
        .filter(|(i, m)| !i.is_empty() && !m.is_empty())
    else {
        return Err(fail(
            "bad_model",
            format!(
                "--model takes <instance>/<id>, e.g. anthropic/claude-opus-5-5: gruntas machines lists {shown}'s instances"
            ),
        ));
    };
    let fix = match a.instances.iter().find(|i| i.name == instance) {
        Some(i) if i.ready => {
            return Ok(ModelRef {
                instance: instance.into(),
                model: id.into(),
            });
        }
        Some(i) => i
            .fix
            .clone()
            .unwrap_or_else(|| format!("{instance} is not ready ({})", i.state)),
        None => {
            let has: Vec<&str> = a.instances.iter().map(|i| i.name.as_str()).collect();
            let has = if has.is_empty() {
                "none".to_string()
            } else {
                has.join(", ")
            };
            format!("it has no instance {instance}: its instances: {has}")
        }
    };
    Err(fail(
        "model_not_ready",
        super::sync::printable(&format!("{shown} can't run {model}: {fix}")),
    ))
}

/// The refusal of a host that is offline, `seen` saying since when.
fn offline(name: &str, seen: &str) -> Error {
    fail(
        "host_offline",
        format!(
            "{} is offline ({seen}): start gruntas there, or gruntas server install",
            super::sync::printable(name)
        ),
    )
}

/// `dir` as the host is asked for it: `~` expanded to `home`, made absolute
/// from `here`, and `.` and trailing slashes dropped — never its links
/// resolved, since its paths are the host's own.
fn absolute(dir: &str, home: &str, here: &std::path::Path) -> Result<String, Error> {
    use std::path::{Path, PathBuf};
    let rest = if dir == "~" {
        Some("")
    } else {
        dir.strip_prefix("~/")
    };
    let path = match rest {
        Some(_) if home.is_empty() => {
            return Err(fail(
                "no_home",
                format!(
                    "--cwd {dir} starts with ~, and HOME is not set: name the directory in full"
                ),
            ));
        }
        Some(rest) => Path::new(home).join(rest),
        None => PathBuf::from(dir),
    };
    let path = if path.is_absolute() {
        path
    } else {
        here.join(path)
    };
    Ok(path.components().collect::<PathBuf>().display().to_string())
}

/// A fresh command id: a random UUID, version 4.
pub(super) fn command_id() -> String {
    let mut b = gruntas_client::e2e::random::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = gruntas_client::e2e::hex(&b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// `gruntas --resume <id>` for a session this machine does not have but can
/// open from sync: it follows it as `gruntas sync attach` does, so the
/// command an artifact card copies works on any of the workspace's
/// machines, not only the one holding the log. None when the id is local,
/// or this machine does not sync, or the registry holds no session under it
/// that this machine's user keys open: `--resume` then goes on as before.
pub(super) fn resume(ctx: &mut Ctx) -> Option<Result<(), Error>> {
    let id = ctx.f.resume.trim().to_string();
    if !gruntas_harness::log::valid_id(&id) {
        return None;
    }
    let dir = gruntas_harness::log::sessions_dir(ctx.io.env).ok()?;
    if dir
        .join(&id)
        .join(gruntas_harness::log::EVENTS_FILE)
        .is_file()
    {
        return None;
    }
    let k = keys(ctx).ok()?;
    let api = signed(ctx, &k, "gruntas --resume").ok()?;
    let s = api.show_sync_session(&id).ok()?;
    gruntas_harness::sync::store::open_session_key(
        &s,
        &id,
        &k.user,
        &k.chain,
        gruntas_client::session_record::Signer::EverHeld,
    )
    .ok()?;
    // Said plainly, on stderr: what follows is stream-json, as
    // `gruntas sync attach` prints it.
    let _ = writeln!(
        ctx.io.stderr,
        "gruntas: session {id} runs on another machine, following it through sync as stream-json (gruntas sessions attach)"
    );
    Some(attach(ctx, &[id]))
}

#[cfg(test)]
mod tests {
    use super::relay_for;

    /// FL23: an asleep machine is shown `asleep (can wake)` when this
    /// machine, or another that is online and awake, is on its subnet and
    /// can send the packet, and says so when none is.
    #[test]
    fn fl23_an_asleep_machine_says_whether_it_can_be_woken() {
        use super::wakeable;
        use gruntas_client::presence::{Announcement, WAKE, WakeInterface};
        let sleeper = Announcement {
            device: "ss".into(),
            name: "build-box".into(),
            asleep: true,
            wake: vec![WakeInterface {
                mac: "aa:bb:cc:00:00:01".into(),
                subnets: vec!["192.168.1.0/24".into()],
                verified: true,
            }],
            subnets: vec!["192.168.1.0/24".into()],
            ..Default::default()
        };
        let peer = Announcement {
            device: "pp".into(),
            name: "mac-mini".into(),
            subnets: vec!["192.168.1.0/24".into()],
            capabilities: vec![WAKE.into()],
            ..Default::default()
        };
        let now: jiff::Timestamp = "2026-10-25T10:00:00Z".parse().unwrap();
        let line = |a: &Announcement, w: &Result<(), gruntas_harness::sync::wake::Unwakeable>| {
            let announced = gruntas_harness::sync::hosts::Announced {
                online: true,
                updated_at: "2026-10-25T10:00:00Z".into(),
                announcement: a.clone(),
            };
            super::looks_of(Some(&announced), true, Some(w), now, "dev").join(" | ")
        };
        let all = [(&sleeper, false), (&peer, true)];
        let from_peer = wakeable(&sleeper, &[], &all, "me");
        assert!(
            line(&sleeper, &from_peer).contains("is asleep, and can be woken"),
            "{}",
            line(&sleeper, &from_peer)
        );
        assert_eq!(
            wakeable(
                &sleeper,
                &["192.168.1.0/24".into()],
                &[(&sleeper, false)],
                "me"
            ),
            Ok(()),
            "this machine first"
        );
        let offline = [(&sleeper, false), (&peer, false)];
        let none = wakeable(&sleeper, &["10.0.0.0/8".into()], &offline, "me");
        assert!(
            line(&sleeper, &none).contains("can't be woken: no machine on its network can wake it"),
            "{}",
            line(&sleeper, &none)
        );
        let nothing = wakeable(
            &Announcement {
                wake: Vec::new(),
                ..sleeper.clone()
            },
            &[],
            &all,
            "me",
        );
        assert!(
            line(&sleeper, &nothing).contains("can't be woken: no way to wake it announced"),
            "{}",
            line(&sleeper, &nothing)
        );
        let unknown = gruntas_harness::sync::hosts::Announced {
            online: true,
            updated_at: "2026-10-25T10:00:00Z".into(),
            announcement: sleeper.clone(),
        };
        assert_eq!(
            super::looks_of(Some(&unknown), true, None, now, "dev"),
            ["is asleep"]
        );
        // This machine is never its own peer: it is the `here` of the plan.
        let me = Announcement {
            device: "me".into(),
            subnets: vec!["192.168.1.0/24".into()],
            capabilities: vec![WAKE.into()],
            ..Default::default()
        };
        assert!(wakeable(&sleeper, &[], &[(&sleeper, false), (&me, true)], "me").is_err());
    }

    /// R-HOST-3: `gruntas machines` shows an announced host's state, its ready
    /// instances with their first model, the others with their fix, and its
    /// directories with the home as `~`.
    #[test]
    fn r_host_3_an_announced_host_is_shown_in_a_few_lines() {
        use gruntas_client::presence::{AnnouncedInstance, Announcement};
        let inst = |name: &str, ready: bool, models: &[&str]| AnnouncedInstance {
            name: name.into(),
            kind: "k".into(),
            ready,
            state: if ready { "ready" } else { "key_not_set" }.into(),
            fix: (!ready).then(|| "set OPENAI_API_KEY".into()),
            models: models.iter().map(|m| m.to_string()).collect(),
            limit: None,
            login: None,
            windows: Vec::new(),
        };
        let announcement = Announcement {
            device: "d".into(),
            name: "a".into(),
            os: "linux".into(),
            version: "0.31.0".into(),
            online_since_ms: 0,
            instances: vec![
                inst("anthropic", true, &["claude-sonnet-4-5", "claude-opus-4-1"]),
                inst("codex", true, &[]),
                inst("openai", false, &[]),
            ],
            directories: vec![
                "/home/ann/code/gruntas".into(),
                "/Users/ann".into(),
                "/srv/x".into(),
                "/root/y".into(),
            ],
            sessions: Vec::new(),
            capacity: None,
            repositories: Vec::new(),
            accepting: false,
            steer: None,
            form: None,
            not_accepting_reason: None,
            assistant_record: 0,
            capabilities: Vec::new(),
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        };
        let mut a = gruntas_harness::sync::hosts::Announced {
            online: true,
            updated_at: "2026-10-25T10:00:00Z".into(),
            announcement,
        };
        let now: jiff::Timestamp = "2026-10-25T10:12:30Z".parse().unwrap();
        let detail = super::detail_of(Some(&a), now, &jiff::tz::TimeZone::UTC);
        let said = |k: &str| {
            detail
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(said("Seen").as_deref(), Some("now"));
        assert_eq!(said("Version").as_deref(), Some("0.31.0"));
        assert_eq!(
            said("Ready").as_deref(),
            Some("anthropic (claude-sonnet-4-5, more), codex")
        );
        assert_eq!(
            said("Not ready").as_deref(),
            Some("openai: set OPENAI_API_KEY")
        );
        assert_eq!(
            said("Directories").as_deref(),
            Some("~/code/gruntas, ~, /srv/x, + 1 more")
        );
        a.online = false;
        assert_eq!(
            super::looks_of(Some(&a), false, None, now, "dev")[0],
            "is offline, last seen 12m ago"
        );
        assert_eq!(super::home_as_tilde("/root/y"), "~/y");
        assert_eq!(super::home_as_tilde("/home/"), "/home/");
        assert_eq!(super::ago("not a time", now), "a while ago");
    }

    /// R-AUP-17: a machine's auto-upgrade is one line under it, as its
    /// announcement says it; a machine that announces none on a release
    /// that has auto-upgrade (its state didn't read) shows nothing there,
    /// and no machine is ever shown "off" unless it says so.
    #[test]
    fn r_aup_17_an_older_machine_shows_nothing_never_off() {
        use gruntas_client::presence::{Announcement, AutoUpgrade, UpgradeState};
        let unread: Announcement = serde_json::from_value(serde_json::json!({ "device": "d", "name": "old", "os": "linux", "version": "2026.12.20", "onlineSinceMs": 0 })).unwrap();
        assert_eq!(unread.auto_upgrade, None);
        let mut a = gruntas_harness::sync::hosts::Announced {
            online: true,
            updated_at: "2026-12-16T14:00:00Z".into(),
            announcement: unread,
        };
        let now: jiff::Timestamp = "2026-12-16T14:00:00Z".parse().unwrap();
        let utc = jiff::tz::TimeZone::UTC;
        assert!(
            !super::detail_of(Some(&a), now, &utc)
                .iter()
                .any(|(k, _)| k == "Upgrades"),
            "nothing about auto-upgrade"
        );
        for version in ["2026.12.5", "2026.12.20", "dev", "0.0.0-golden"] {
            a.announcement.version = version.into();
            assert!(
                !super::detail_of(Some(&a), now, &utc)
                    .iter()
                    .any(|(_, v)| v.contains("off")),
                "{version}: never off"
            );
        }
        let says = |a: &mut gruntas_harness::sync::hosts::Announced, u: AutoUpgrade| {
            a.announcement.auto_upgrade = Some(u);
            let d = super::detail_of(Some(a), now, &utc);
            format!(
                "auto-upgrade: {}",
                d.iter()
                    .find(|(k, _)| k == "Upgrades")
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            )
        };
        let due = "2026-12-17T03:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond();
        assert_eq!(
            says(
                &mut a,
                AutoUpgrade {
                    state: UpgradeState::On,
                    staged: Some("2026.12.16".into()),
                    restart_due_ms: Some(due),
                    ..AutoUpgrade::default()
                }
            ),
            "auto-upgrade: 2026.12.16 staged, restarts tonight"
        );
        assert_eq!(
            says(
                &mut a,
                AutoUpgrade {
                    state: UpgradeState::Paused,
                    reason: Some("2026.12.17 failed to start twice".into()),
                    ..AutoUpgrade::default()
                }
            ),
            "auto-upgrade: paused: 2026.12.17 failed to start twice. Resume with gruntas upgrade"
        );
        assert_eq!(
            says(
                &mut a,
                AutoUpgrade {
                    state: UpgradeState::Blocked,
                    reason: Some("can't verify 2026.12.18".into()),
                    ..AutoUpgrade::default()
                }
            ),
            "auto-upgrade: blocked: can't verify 2026.12.18. Reinstall gruntas"
        );
        assert_eq!(
            says(
                &mut a,
                AutoUpgrade {
                    state: UpgradeState::Off,
                    ..AutoUpgrade::default()
                }
            ),
            "auto-upgrade: off"
        );
        assert_eq!(
            says(
                &mut a,
                AutoUpgrade {
                    state: UpgradeState::Unsupported,
                    reason: Some("installed by npm".into()),
                    ..AutoUpgrade::default()
                }
            ),
            "auto-upgrade: unsupported: installed by npm"
        );
    }

    /// R-AUP-17, AU12: a machine announcing no auto-upgrade from a release
    /// older than auto-upgrade (2026.12.18) says so, with what to run on it:
    /// `gruntas upgrade`, then a restart of its server, never a stop (D16).
    /// A source or golden build, or a release with auto-upgrade, does not.
    #[test]
    fn r_aup_17_a_machine_older_than_auto_upgrade_says_how_to_join_it() {
        use gruntas_client::presence::Announcement;
        let on = |version: &str| {
            let announcement: Announcement = serde_json::from_value(serde_json::json!({ "device": "d", "name": "m3", "os": "macos", "version": version, "onlineSinceMs": 0 })).unwrap();
            assert_eq!(announcement.auto_upgrade, None);
            let a = gruntas_harness::sync::hosts::Announced {
                online: true,
                updated_at: "2026-12-20T14:00:00Z".into(),
                announcement,
            };
            super::detail_of(
                Some(&a),
                "2026-12-20T14:00:00Z".parse().unwrap(),
                &jiff::tz::TimeZone::UTC,
            )
            .into_iter()
            .find(|(k, _)| k == "Upgrades")
            .map(|(_, v)| v)
        };
        let said = on("2026.12.5").expect("a line for 2026.12.5");
        assert_eq!(
            said,
            "older than auto-upgrade: on it, run gruntas upgrade, then gruntas server restart"
        );
        assert!(
            !said.contains("server stop") && !said.contains("off"),
            "{said}"
        );
        assert!(
            on("2026.12.17").is_some() && on("0.31.0").is_some(),
            "every release before 2026.12.18"
        );
        for version in [
            "2026.12.18",
            "2026.12.26",
            "dev",
            "0.0.0-golden",
            "0.9.0-12-gabc",
        ] {
            assert_eq!(on(version), None, "{version}");
        }
    }

    /// R-HOST-4, R-SWITCH-4: `gruntas sync new` refuses, from the host's
    /// announcement, a host that is offline, a directory it did not offer
    /// and a model it has no ready instance for, each with its fix; with no
    /// `--model` it takes the first ready instance's first model.
    #[test]
    fn r_host_4_sync_new_checks_the_announcement_before_it_sends() {
        use gruntas_client::presence::{AnnouncedInstance, Announcement};
        let inst = |name: &str, ready: bool, models: &[&str]| AnnouncedInstance {
            name: name.into(),
            kind: "k".into(),
            ready,
            state: if ready { "ready" } else { "keyNotSet" }.into(),
            fix: (!ready).then(|| format!("set the key of {name}")),
            models: models.iter().map(|m| m.to_string()).collect(),
            limit: None,
            login: None,
            windows: Vec::new(),
        };
        let announcement = Announcement {
            device: "d".into(),
            name: "desk".into(),
            os: "linux".into(),
            version: "0.31.0".into(),
            online_since_ms: 0,
            instances: vec![
                inst("openai", false, &["gpt-5"]),
                inst("codex", true, &[]),
                inst("anthropic", true, &["claude-opus-5-5", "claude-sonnet-5-5"]),
            ],
            directories: vec!["/home/ann/app".into(), "/srv/x".into()],
            sessions: Vec::new(),
            capacity: None,
            repositories: Vec::new(),
            accepting: false,
            steer: None,
            form: None,
            not_accepting_reason: None,
            assistant_record: 0,
            capabilities: Vec::new(),
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        };
        let mut a = gruntas_harness::sync::hosts::Announced {
            online: true,
            updated_at: "2026-10-25T10:00:00Z".into(),
            announcement,
        };
        let now: jiff::Timestamp = "2026-10-25T10:12:30Z".parse().unwrap();
        let refused =
            |a: Option<&gruntas_harness::sync::hosts::Announced>, cwd: &str, model: &str| {
                let e = super::startable("desk", a, cwd, model, now).unwrap_err();
                (e.code(), e.fix())
            };
        let ok = super::startable("desk", Some(&a), "/home/ann/app", "", now).unwrap();
        assert_eq!(
            ok.to_string(),
            "anthropic/claude-opus-5-5",
            "the first ready instance with a model"
        );
        assert_eq!(
            super::startable(
                "desk",
                Some(&a),
                "/srv/x",
                "anthropic/claude-sonnet-5-5",
                now
            )
            .unwrap()
            .to_string(),
            "anthropic/claude-sonnet-5-5"
        );
        assert_eq!(
            refused(Some(&a), "/home/ann/other", ""),
            (
                "directory_not_offered".into(),
                "desk does not offer /home/ann/other; it offers: /home/ann/app, /srv/x".into()
            )
        );
        assert_eq!(
            refused(Some(&a), "/srv/x", "openai/gpt-5"),
            (
                "model_not_ready".into(),
                "desk can't run openai/gpt-5: set the key of openai".into()
            )
        );
        assert_eq!(
            refused(Some(&a), "/srv/x", "xai/grok-4").1,
            "desk can't run xai/grok-4: it has no instance xai: its instances: openai, codex, anthropic"
        );
        assert_eq!(
            refused(Some(&a), "/srv/x", "claude-opus-5-5").0,
            "bad_model"
        );
        a.announcement.instances.retain(|i| !i.ready);
        assert_eq!(
            refused(Some(&a), "/srv/x", ""),
            (
                "no_ready_model".into(),
                "desk has no ready model: openai: set the key of openai".into()
            )
        );
        a.online = false;
        assert_eq!(refused(Some(&a), "/srv/x", ""), ("host_offline".into(), "desk is offline (last seen 12m ago): start gruntas there, or gruntas server install".into()));
        assert_eq!(
            refused(None, "/srv/x", "").1,
            "desk is offline (not announced): start gruntas there, or gruntas server install"
        );
    }

    /// R-HOST-4: `--host` names a machine on the list by its name in any
    /// case, or by 8+ hex characters of its id; none is said. (The list
    /// itself refuses two names alike.)
    #[test]
    fn r_host_4_sync_new_finds_its_host_by_name_or_id() {
        use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
        use gruntas_client::e2e::{DeviceKey, SigningKey};
        let subject = |name: &str, kind: Kind| {
            let (d, s) = (DeviceKey::generate(), SigningKey::generate());
            (
                Subject {
                    kind,
                    name: name.into(),
                    os: "linux".into(),
                    device: d.public(),
                    signing: s.public(),
                },
                s,
            )
        };
        let ((desk, signing), (kit, kit_key)) = (
            subject("Desk", Kind::Device),
            subject("recovery", Kind::Recovery),
        );
        let (twin, laptop) = (
            subject("twin", Kind::Device).0,
            subject("laptop", Kind::Device).0,
        );
        let (chain, start) =
            Chain::start(desk.clone(), &signing, Some((kit.clone(), &kit_key)), 1).unwrap();
        let (chain, _) = chain
            .batch(
                &start.newest,
                vec![Change::Add(twin.clone()), Change::Add(laptop)],
                desk.id(),
                &signing,
                2,
            )
            .unwrap();
        let roster =
            gruntas_harness::sync::machine_names::roster_of(&chain, "", &Default::default(), None);
        let none = super::Named::new(Default::default(), roster.clone());
        let found = |asked: &str| {
            super::find_host(&chain, &none, asked)
                .map(|d| d.id())
                .map_err(|e| e.code())
        };
        assert_eq!(found("desk"), Ok(desk.id()));
        assert_eq!(
            found(&desk.id().to_string()[..8].to_uppercase()),
            Ok(desk.id())
        );
        assert_eq!(found(&twin.id().to_string()[..10]), Ok(twin.id()));
        assert_eq!(
            found(&desk.id().to_string()[..7]),
            Err("no_host".into()),
            "fewer than 8 characters is a name"
        );
        assert_eq!(
            found("recovery"),
            Err("no_host".into()),
            "the kit is no machine"
        );
        assert_eq!(found(&kit.id().to_string()[..8]), Err("no_host".into()));
        assert_eq!(found("TWIN"), Ok(twin.id()));
        assert_eq!(
            super::find_host(&chain, &none, "nope").unwrap_err().fix(),
            "No machine answers to \"nope\". Name one of: desk, twin, laptop."
        );
        // MN03 (D8): by a chosen name's handle and an alias too; one two
        // machines answer to is refused naming both.
        use gruntas_client::machine_names::{Change as NameChange, ChangedBy, Names};
        let mut names = Names::default();
        let by = ChangedBy::Person {
            device: desk.id().to_string(),
        };
        let now = jiff::Timestamp::now();
        names
            .apply(
                &desk.id().to_string(),
                &NameChange::Rename {
                    name: "Elvinas' Desk".into(),
                },
                &by,
                now,
                &roster,
            )
            .unwrap();
        names
            .apply(
                &twin.id().to_string(),
                &NameChange::AliasAdd {
                    alias: "studio".into(),
                },
                &by,
                now,
                &roster,
            )
            .unwrap();
        let named = super::Named::new(names, roster);
        let found = |asked: &str| {
            super::find_host(&chain, &named, asked)
                .map(|d| d.id())
                .map_err(|e| e.code())
        };
        assert_eq!(found("elvinas-desk"), Ok(desk.id()));
        assert_eq!(found("Desk"), Ok(desk.id()), "the chain name still answers");
        assert_eq!(found("studio"), Ok(twin.id()));
    }

    /// `--cwd` is the host's path: `~` expanded and made absolute, never
    /// resolved. A command id is a version 4 UUID, and a host's refusal code
    /// is reported only in gruntas's own shape.
    #[test]
    fn r_host_4_sync_new_asks_for_an_absolute_path_under_a_fresh_uuid() {
        let here = std::path::Path::new("/work/here");
        assert_eq!(
            super::absolute("~/app/", "/home/ann", here).unwrap(),
            "/home/ann/app"
        );
        assert_eq!(
            super::absolute("~", "/home/ann", here).unwrap(),
            "/home/ann"
        );
        assert_eq!(
            super::absolute("app/./x", "/home/ann", here).unwrap(),
            "/work/here/app/x"
        );
        assert_eq!(super::absolute("/srv/../x", "", here).unwrap(), "/srv/../x");
        assert_eq!(
            super::absolute("~/x", "", here).unwrap_err().code(),
            "no_home"
        );
        let id = super::command_id();
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12],
            "{id}"
        );
        assert!(
            parts[2].starts_with('4')
                && "89ab".contains(&parts[3][..1])
                && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit()),
            "{id}"
        );
        assert_ne!(id, super::command_id());
        assert_eq!(
            super::refusal_code("directory_not_offered"),
            "directory_not_offered"
        );
        for odd in ["", "Bad", "x\u{1b}[2J", &"x".repeat(65)] {
            assert_eq!(super::refusal_code(odd), "host_refused", "{odd:?}");
        }
    }

    /// A production registry's devices dial the hosted relay on its domain
    /// with no `GRUNTAS_RELAY_URL`; a stand-in or custom registry keeps the local
    /// relay, and `GRUNTAS_RELAY_URL` always wins.
    #[test]
    fn r_relay_1_the_production_registry_defaults_to_the_hosted_relay() {
        assert_eq!(
            relay_for("", "https://api.gruntas.com/v1"),
            "wss://relay.gruntas.com"
        );
        assert_eq!(
            relay_for(" ", "https://api.gruntas.com/v1/"),
            "wss://relay.gruntas.com"
        );
        assert_eq!(
            relay_for("", "https://api.krowk.com/v1"),
            "wss://relay.krowk.com"
        );
        assert_eq!(
            relay_for("", "http://127.0.0.1:3000/v1"),
            "ws://127.0.0.1:7790"
        );
        assert_eq!(
            relay_for("", "https://staging.example.com/v1"),
            "ws://127.0.0.1:7790"
        );
        assert_eq!(
            relay_for("ws://10.0.0.2:7790", "https://api.gruntas.com/v1"),
            "ws://10.0.0.2:7790"
        );
    }

    /// Ticket 42: kept ticket keys stand in only for the registry they came
    /// from, and only for a day after the fetch that listed them.
    #[test]
    fn kept_ticket_keys_are_read_back_only_for_their_registry_and_within_a_day() {
        use super::{TICKET_KEYS_KEPT_MS, kept_keys};
        let (registry, fetched) = ("https://api.gruntas.com/v1", 1_790_000_000_000_i64);
        let kept = |registry: &str| {
            serde_json::json!({"registry": registry, "fetchedMs": fetched, "ticketKeys": {"00000000000000aa": "ab".repeat(32)}}).to_string()
        };

        let roster = kept_keys(&kept(registry), registry, fetched + 1000)
            .expect("the same registry's, a second later");
        assert_eq!(roster.keys, [([0, 0, 0, 0, 0, 0, 0, 0xaa], [0xab; 32])]);
        assert!(
            kept_keys(&kept(registry), registry, fetched + TICKET_KEYS_KEPT_MS).is_some(),
            "a day on"
        );
        assert!(
            kept_keys(&kept(registry), registry, fetched + TICKET_KEYS_KEPT_MS + 1).is_none(),
            "past a day"
        );
        assert!(
            kept_keys(&kept(registry), registry, fetched - 1).is_none(),
            "fetched in the future"
        );
        assert!(
            kept_keys(&kept("http://127.0.0.1:3000/v1"), registry, fetched).is_none(),
            "another registry's"
        );
        let undated = serde_json::json!({"registry": registry, "ticketKeys": {"00000000000000aa": "ab".repeat(32)}}).to_string();
        assert!(
            kept_keys(&undated, registry, fetched).is_none(),
            "no fetch time"
        );
        assert!(kept_keys("not json", registry, fetched).is_none());
    }

    /// Ticket 42: a fetch that failed leaves the kept keys standing only
    /// when the registry could not answer, never when it answered no.
    #[test]
    fn kept_ticket_keys_stand_in_only_for_a_registry_that_could_not_answer() {
        use super::unreachable;
        let e = |status: u16, code: &str| gruntas_api::Error {
            status,
            body: [("error".to_string(), serde_json::json!(code))]
                .into_iter()
                .collect(),
        };
        assert!(unreachable(&e(0, "")), "nothing answered");
        assert!(unreachable(&e(502, "")));
        assert!(unreachable(&e(429, "rate_limited")));
        assert!(
            !unreachable(&e(503, "relay_tickets_unconfigured")),
            "the registry says it has none"
        );
        assert!(
            !unreachable(&e(404, "no_such_endpoint")),
            "a registry that publishes none"
        );
        let mut marked = e(409, "conflict");
        marked
            .body
            .insert("retryable".into(), serde_json::json!(true));
        assert!(
            !unreachable(&marked),
            "by the status, whatever the body says"
        );
    }
}
