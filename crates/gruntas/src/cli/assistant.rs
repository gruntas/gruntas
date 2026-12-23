//! `gruntas assistant on|off|move|resume` (the assistant's D13, D14,
//! R-AST-1): the person turning the assistant on, off and moving it, on a
//! terminal only, by writing the assistant record every machine follows.
//! And `gruntas assistant`, the line `gruntas status` shows too: the
//! assistant's machine, account, mode, lease and pause.
//!
//! Each refuses off a terminal before it reads anything: an agent's shell
//! has none to answer on, so no agent turns the assistant on, moves it to
//! a machine of its choosing or renews its lease. `on` and `move` list
//! every machine the assistant will be able to act on, and those left out
//! (`steer: children`, or never said) with how to add them, say whose usage
//! runs use, and ask for a yes. `on` on the designated machine while it is
//! on renews the lease and keeps the epoch. `off` from any paired device
//! raises the epoch at once, with no question: stopping is never the risky
//! way. `resume` lifts a cap pause and keeps the epoch.
//!
//! The record is read and written on the registry's person-scoped records
//! (`sync::records::Registry`), with signed calls from this device; every
//! machine's daemon follows it at its presence refresh (`sync::records`).

use super::Ctx;
use super::synced::{Keys, keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::assistant::designation::{
    self, Designate, DesignationRefusal, Machine, Reach, Turned, UpdateError, Writer,
};
use gruntas_client::assistant::{
    AssistantRecord, DEFAULT_BRIEF, Fetched, OpenRecord, RecordKind, RecordStore, open_notebook,
    plans,
};
use gruntas_client::device_chain::Kind;
use gruntas_client::e2e::DeviceId;
use gruntas_harness::sync::records::Registry;
use serde_json::json;

mod brief;
pub(super) use brief::{brief, focus};

/// What every subcommand works with: this machine's keys, the person, the
/// machines on the device list with their announced `steer`, and the store.
struct World {
    k: Keys,
    person: String,
    machines: Vec<Machine>,
    api: gruntas_api::Client,
    /// The highest revision of the assistant record this machine accepted
    /// (`sync::records`): a lower one read is refused, never built on.
    seen: u64,
    /// The devices with a presence up, loaded with `steer`: those online.
    online: Vec<String>,
    /// The highest notebook revision this machine accepted: the floor a
    /// notebook read here is held to.
    seen_notebook: u64,
    /// Each device's announced accounts, by name and kind (loaded with
    /// `steer`): what says another machine's account's harness.
    announced: Vec<(String, Vec<gruntas_client::presence::AnnouncedInstance>)>,
    /// The machines that announced (loaded with `steer`) a build older
    /// than the attributed assistant record (Telegram spec D14): they
    /// refuse the assistant's actions until upgraded.
    outdated: Vec<String>,
    /// The approval keys this machine pinned: a phone's widening entries
    /// count here only under one (D14).
    pins: Vec<gruntas_client::approval::Pin>,
    /// The highest assistant record epoch this machine accepted.
    epoch: u64,
    /// Whether this machine accepted an attributed assistant record.
    attributed: bool,
    /// What this machine keeps against an entry a machine signed before
    /// being put back (D14).
    floors: gruntas_client::assistant::attributed::Floors,
}

impl World {
    /// With `steer`, each machine's announced setting too: `off` and
    /// `resume` go without, so stopping never waits on presences.
    fn load(ctx: &Ctx, what: &str, steer: bool) -> Result<World, Error> {
        // The device list brought up to date before anything is sealed.
        super::synced::current(ctx)?;
        let k = keys(ctx)?;
        let api = signed(ctx, &k, what)?;
        let person = api.user_id()?;
        let presences = match api.list_presences() {
            _ if !steer => Vec::new(),
            Ok(p) => p,
            Err(e) if e.status == 404 => Vec::new(),
            Err(e) => return Err(e),
        };
        let online = presences
            .iter()
            .map(|p| p.device.to_ascii_lowercase())
            .collect();
        let announced: Vec<gruntas_client::presence::Announcement> = presences
            .into_iter()
            .filter_map(|p| {
                let d = DeviceId::parse(&p.device)?;
                gruntas_client::presence::open(&p.sealed, &d, &k.user, &k.chain).ok()
            })
            .collect();
        let steer: Vec<(String, Option<gruntas_client::presence::Steer>)> = announced
            .iter()
            .map(|a| (a.device.clone(), a.steer))
            .collect();
        let outdated = announced
            .iter()
            .filter(|a| a.assistant_record < gruntas_client::assistant::attributed::FORMAT)
            .map(|a| a.device.clone())
            .collect();
        let announced = announced
            .into_iter()
            .map(|a| (a.device, a.instances))
            .collect();
        let machines = k
            .chain
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Device)
            .map(|d| {
                let device = d.id().to_string();
                let steer = steer
                    .iter()
                    .find(|(id, _)| *id == device)
                    .and_then(|(_, s)| *s);
                Machine {
                    device,
                    name: d.name.clone(),
                    steer,
                }
            })
            .collect();
        let home = super::chain::home(ctx).ok();
        let seen = home.as_ref().map_or(0, |h| {
            gruntas_harness::sync::records::seen_assistant(h, &person, &k.device)
        });
        let seen_notebook = home.as_ref().map_or(0, |h| {
            gruntas_harness::sync::records::seen_notebook(h, &person, &k.device)
        });
        let epoch = home.as_ref().map_or(0, |h| {
            gruntas_harness::sync::records::seen_assistant_epoch(h, &person, &k.device)
        });
        let pins = home
            .as_deref()
            .map_or_else(Vec::new, gruntas_harness::sync::remote::pins_in);
        let attributed = home.as_ref().is_some_and(|h| {
            gruntas_harness::sync::records::seen_attributed(h, &person, &k.device)
        });
        let floors = home.as_ref().map_or_else(Default::default, |h| {
            gruntas_harness::sync::records::seen_floors(h, &person, &k.device)
        });
        Ok(World {
            k,
            person,
            machines,
            api,
            seen,
            online,
            seen_notebook,
            announced,
            outdated,
            pins,
            epoch,
            attributed,
            floors,
        })
    }

    fn store(&self) -> Registry<'_> {
        Registry(&self.api)
    }

    fn me(&self) -> String {
        self.k.device.to_string()
    }

    fn at(&self) -> OpenRecord<'_> {
        OpenRecord {
            person: &self.person,
            keys: &self.k.user,
            chain: &self.k.chain,
            seen: Some(self.seen).filter(|&s| s > 0),
            pins: &self.pins,
            epoch: self.epoch,
            attributed: self.attributed,
            floors: &self.floors,
        }
    }

    fn name(&self, device: &str) -> String {
        self.machines
            .iter()
            .find(|m| m.device == device)
            .map_or_else(
                || {
                    format!(
                        "device {}",
                        super::sync::printable(&device.chars().take(8).collect::<String>())
                    )
                },
                |m| super::sync::printable(&m.name),
            )
    }

    /// The machine `given` names: its name (any case), or 8 or more
    /// characters of its device id.
    fn machine(&self, given: &str) -> Result<&Machine, Error> {
        let g = given.trim();
        let by_name: Vec<&Machine> = self
            .machines
            .iter()
            .filter(|m| m.name.eq_ignore_ascii_case(g))
            .collect();
        let found: Vec<&Machine> = if by_name.is_empty() && g.len() >= 8 {
            self.machines
                .iter()
                .filter(|m| m.device.starts_with(&g.to_ascii_lowercase()))
                .collect()
        } else {
            by_name
        };
        match found.as_slice() {
            [one] => Ok(one),
            [] => Err(crate::output::errors::no_machine(
                &g.escape_debug().to_string(),
            )),
            _ => Err(fail(
                "machine_ambiguous",
                format!(
                    "{:?} names more than one of your machines. Give 8 or more characters of its id",
                    g.escape_debug().to_string()
                ),
            )),
        }
    }

    /// The record, none when none was ever written.
    fn stored(&self) -> Result<Option<AssistantRecord>, Error> {
        designation::read::<DesignationRefusal>(&self.store(), &self.at())
            .map(|o| o.map(|o| o.record))
            .map_err(update_error)
    }

    fn read(&self) -> Result<AssistantRecord, Error> {
        self.stored().map(Option::unwrap_or_default)
    }

    fn write<T>(
        &self,
        change: impl FnMut(&AssistantRecord) -> Result<(AssistantRecord, T), DesignationRefusal>,
    ) -> Result<(AssistantRecord, T), Error> {
        let signing = self.k.signing()?;
        let at = self.at();
        designation::update(
            &Writer {
                store: &self.store(),
                at: &at,
                me: &self.k.device,
                signing: &signing,
            },
            change,
        )
        .map(|(o, t)| (o.record, t))
        .map_err(update_error)
    }
}

fn update_error(e: UpdateError<DesignationRefusal>) -> Error {
    match e {
        UpdateError::Refused(r) => fail(r.code(), r.to_string()),
        UpdateError::Record(r) => fail(r.code(), r.to_string()),
        UpdateError::Store(_) => fail("records_unreachable", e.to_string()),
        UpdateError::Conflict { .. } => fail("record_conflict", e.to_string()),
    }
}

/// Refused off a terminal (D13): nothing is read or written.
fn person(ctx: &Ctx, what: &str) -> Result<(), Error> {
    super::chain::need_person(ctx, &format!("gruntas assistant {what}"), false)
}

fn yes(ctx: &mut Ctx, question: &str) -> Result<(), Error> {
    if super::input::person_yes(ctx, "confirm", question)? {
        return Ok(());
    }
    Err(crate::output::errors::cancelled())
}

fn no_args(args: &[String], what: &str) -> Result<(), Error> {
    match args.first() {
        Some(extra) => Err(fail(
            "bad_argument",
            format!(
                "gruntas assistant {what} takes no {:?}",
                extra.escape_debug().to_string()
            ),
        )),
        None => Ok(()),
    }
}

/// `--include`'s machines and `extra`, as device ids: the machines the
/// person named.
fn named(ctx: &Ctx, w: &World, extra: &str) -> Result<Vec<String>, Error> {
    let mut out = vec![extra.to_string()];
    for given in &ctx.f.include {
        out.push(w.machine(given)?.device.clone());
    }
    Ok(out)
}

fn lease_end(d: &gruntas_client::assistant::Designation) -> String {
    designation::lease_lapses(d).map_or_else(
        || "now (its start does not read)".into(),
        |t| t.strftime("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

/// Refused before the yes when the assistant can't run on `account` on
/// `device` (D2, as `assistant::adapter` refuses it where a run starts):
/// the harness `named` (pi is only ever named; pi's account is a Claude
/// Code one), else the one the account's kind runs — this machine's own
/// config, read without changing it, for itself, else what `device`
/// announced. An account of no harness's kind here (an API key's, which
/// becomes one on first use), or unknown here, is left to the run's own
/// check. Returns the harness named, as the designation records it, so the
/// designated daemon starts that one.
fn runs_there(
    ctx: &Ctx,
    w: &World,
    device: &str,
    account: &str,
    named: Option<&str>,
) -> Result<Option<String>, Error> {
    use gruntas_harness::assistant::Harness;
    let local = || {
        let cfg = gruntas_harness::instances::from_config_json(&super::prompt::config_json().ok()?)
            .ok()?;
        let reg = gruntas_harness::instances::Registry::resolve(&cfg, ctx.io.env);
        reg.instances
            .get(&reg.current(account))
            .map(|r| r.kind.to_string())
    };
    let kind = if device == w.me() { local() } else { None };
    let kind = kind.or_else(|| {
        w.announced
            .iter()
            .find(|(d, _)| d == device)?
            .1
            .iter()
            .find(|i| i.name == account)
            .map(|i| i.kind.clone())
    });
    let of_kind = kind.as_deref().and_then(Harness::of_kind);
    let named = match named.map(str::trim) {
        None | Some("") => None,
        Some(h) => Some(Harness::parse(h).map_err(|e| fail("bad_argument", e))?),
    };
    let refused = |why: String| {
        fail(
            "assistant_harness_refused",
            format!(
                "the assistant can't run on account {} on {}: {why}",
                super::sync::printable(account),
                w.name(device)
            ),
        )
    };
    let recorded = named.map(|h| h.word().to_string());
    let Some(harness) = named.or(of_kind) else {
        return Ok(recorded);
    };
    if let Some(why) = harness.refusal() {
        return Err(refused(why.to_string()));
    }
    match of_kind {
        Some(k) if k != harness.account_harness() => Err(refused(format!(
            "it is not a {} account",
            harness.account_harness().name()
        ))),
        _ => Ok(recorded),
    }
}

/// The harness `on` or `move` designates: `--harness`, else the one the
/// designation before named while the account stays its own.
fn harness_named(
    ctx: &Ctx,
    before: Option<&gruntas_client::assistant::Designation>,
) -> Option<String> {
    let account = ctx.f.account.trim();
    match ctx.f.harness.trim() {
        "" => before
            .filter(|d| account.is_empty() || d.account == account)
            .and_then(|d| d.harness.clone()),
        h => Some(h.to_string()),
    }
}

/// The reach as `on` and `move` show it before asking.
fn show_reach(
    ctx: &mut Ctx,
    w: &World,
    reach: &Reach,
    designated: &str,
    account: &str,
    harness: Option<&str>,
) {
    let me = w.me();
    let mut out = String::from("Gruntas will be able to act on these machines:\n");
    for m in &reach.reach {
        let mut notes = Vec::new();
        if m.device == designated {
            notes.push("designated");
        }
        if m.device == me {
            notes.push("this machine");
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        out += &format!("  {}{notes}\n", super::sync::printable(&m.name));
    }
    if !reach.skipped.is_empty() {
        out += "Left out, refusing everything the assistant sends them:\n";
        for (m, why) in &reach.skipped {
            out += &format!(
                "  {}  {why}; add it with --include {}\n",
                super::sync::printable(&m.name),
                super::sync::printable(&m.name)
            );
        }
    }
    let on = if harness == Some("pi") { "pi, on " } else { "" };
    out += &format!(
        "Runs use {on}the usage of account {} on {}.\n",
        super::sync::printable(account),
        w.name(designated)
    );
    for line in outdated(w, &reach.devices()) {
        out += &format!("{line}\n");
    }
    let _ = write!(ctx.io.stderr, "{out}");
}

/// A line for each machine in `reach` that announced a build older than
/// the attributed assistant record (Telegram spec D14): it finds no record
/// of the kind it reads and refuses the assistant's actions until upgraded.
fn outdated(w: &World, reach: &[String]) -> Vec<String> {
    reach
        .iter()
        .filter(|m| w.outdated.contains(m))
        .map(|m| {
            format!(
                "{} needs updating before it takes the assistant's actions.",
                w.name(m)
            )
        })
        .collect()
}

/// `gruntas assistant on [--host <machine>] [--account <account>] [--brief
/// <time>] [--wrap <time>|off] [--include <machine>]…` (D13; the Telegram
/// spec, D13). `--brief` and `--wrap` are written as the record's own
/// times, outside the designation; the brief's into the designation too,
/// for a machine older than this release.
pub(super) fn on(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "on")?;
    no_args(args, "on")?;
    let w = World::load(ctx, "gruntas assistant on", true)?;
    let me = w.me();
    let host = if ctx.f.host.trim().is_empty() {
        me.clone()
    } else {
        w.machine(&ctx.f.host)?.device.clone()
    };
    let record = w.read()?;
    let current = record.current();
    // From any terminal, naming the designated machine (itself, or with
    // --host): a renewal, keeping the epoch.
    let renewing = current.is_some_and(|d| d.device == host);
    if let Some(d) = current.filter(|_| !renewing) {
        let r = DesignationRefusal::AlreadyOn {
            device: d.device.clone(),
        };
        let name = w.name(&d.device);
        return Err(
            Problem::new(r.code(), format!("The assistant is on {name}"))
                .why("Renew it, or move it with gruntas assistant move <machine>")
                .fix(
                    "Renew it",
                    format!(
                        "gruntas assistant on --host {}",
                        if name.contains(char::is_whitespace) {
                            format!("{name:?}")
                        } else {
                            name.to_string()
                        }
                    ),
                )
                .into(),
        );
    }
    let last = record.designation.as_ref();
    let account = match ctx.f.account.trim() {
        "" => last.map(|d| d.account.clone()).ok_or_else(|| {
            Error::from(
                Problem::new(
                    "missing_argument",
                    "Pass the account the assistant's runs use",
                )
                .fix("Like this", "gruntas assistant on --account claude:work"),
            )
        })?,
        a => a.to_string(),
    };
    let brief_given = !ctx.f.brief.trim().is_empty();
    let brief = match ctx.f.brief.trim() {
        "" => record
            .brief_at
            .clone()
            .or_else(|| last.map(|d| d.brief.clone()))
            .unwrap_or_else(|| DEFAULT_BRIEF.to_string()),
        b => b.to_string(),
    };
    designation::brief_time(&brief).map_err(|r| fail(r.code(), r.to_string()))?;
    // None: the wrap left as it is; Some(None): turned off.
    let wrap = match ctx.f.wrap.trim() {
        "" => None,
        t if t.eq_ignore_ascii_case("off") => Some(None),
        t => {
            designation::brief_time(t).map_err(|_| {
                fail(
                    "bad_wrap_time",
                    format!(
                        "{:?} is not a wrap time: give it as HH:MM, 24-hour, or off",
                        super::sync::printable(t)
                    ),
                )
            })?;
            Some(Some(t.to_string()))
        }
    };
    let harness = runs_there(
        ctx,
        &w,
        &host,
        &account,
        harness_named(ctx, last).as_deref(),
    )?;
    // A renewal keeps every machine in the reach now: it never shrinks it.
    let mut named = named(ctx, &w, &host)?;
    named.extend(
        current
            .filter(|_| renewing)
            .map(|d| d.reach.clone())
            .unwrap_or_default(),
    );
    let reach = designation::reach(&w.machines, &named);
    show_reach(ctx, &w, &reach, &host, &account, harness.as_deref());
    let question = match current {
        Some(d) if renewing => {
            let since = d.lease_start.parse::<jiff::Timestamp>().map_or_else(
                |_| d.lease_start.clone(),
                |t| t.strftime("%Y-%m-%d").to_string(),
            );
            format!(
                "The assistant has been on since {since} on {}, its lease ending {}. Keep it on for 30 more days?",
                w.name(&d.device),
                lease_end(d)
            )
        }
        _ => {
            let _ = writeln!(
                ctx.io.stderr,
                "It starts in shadow mode: Gruntas recommends and keeps score, and answers nothing until you accept a rule."
            );
            "Turn the assistant on?".to_string()
        }
    };
    yes(ctx, &question)?;
    let want = Designate {
        device: host,
        account,
        harness,
        reach: reach.devices(),
        brief: brief.clone(),
    };
    let now = jiff::Timestamp::now();
    let (written, turned) = w.write(|r| {
        let (mut next, turned) = designation::turn_on(r, &want, record.epoch, now)?;
        if brief_given {
            next.brief_at = Some(brief.clone());
        }
        if let Some(wrap) = &wrap {
            next.wrap_at = wrap.clone();
        }
        Ok((next, turned))
    })?;
    report(ctx, &w, &written, turned)
}

/// `gruntas assistant off` (D13): the epoch raised, from any paired
/// device's terminal, with no question.
pub(super) fn off(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "off")?;
    no_args(args, "off")?;
    let w = World::load(ctx, "gruntas assistant off", false)?;
    let signing = w.k.signing()?;
    let at = w.at();
    let writer = Writer {
        store: &w.store(),
        at: &at,
        me: &w.k.device,
        signing: &signing,
    };
    match designation::update(&writer, designation::turn_off) {
        Ok((written, turned)) => report(ctx, &w, &written.record, turned),
        Err(UpdateError::Refused(DesignationRefusal::Off)) => match w.stored()? {
            Some(r) => say(
                ctx,
                "The assistant is off already.",
                json!({ "on": false, "epoch": r.epoch }),
            ),
            None => say(
                ctx,
                "No assistant record was found: the assistant was never turned on.",
                json!({ "on": false, "epoch": 0 }),
            ),
        },
        // The record no longer opens here: stopping must not depend on it.
        Err(UpdateError::Record(why)) => {
            let (written, replaced) = designation::overwrite_off(&writer).map_err(update_error)?;
            // A record one of your devices signed keeps its entries (D14).
            let gone = if written.record.rules.is_empty() && written.record.focus.is_none() {
                " Its rules and focus are gone."
            } else {
                ""
            };
            // None to replace: the attributed record this machine accepted
            // is missing, and one with the assistant off took its place.
            let _ = match replaced {
                0 => writeln!(
                    ctx.io.stderr,
                    "No assistant record could be read here ({why}); one with the assistant off was written in its place."
                ),
                _ => writeln!(
                    ctx.io.stderr,
                    "The assistant record at revision {replaced} does not open here ({why}); it was replaced with one that has the assistant off.{gone}"
                ),
            };
            report(ctx, &w, &written.record, Turned::Off)
        }
        Err(e) => Err(update_error(e)),
    }
}

/// `gruntas assistant move <machine> [--account <account>] [--include
/// <machine>]…` (D13).
pub(super) fn move_to(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "move")?;
    let [target] = args else {
        return Err(Problem::new(
            "missing_argument",
            "Pass the machine to move the assistant to",
        )
        .fix("Like this", "gruntas assistant move <machine>")
        .into());
    };
    let w = World::load(ctx, "gruntas assistant move", true)?;
    let to = w.machine(target)?.device.clone();
    let record = w.read()?;
    let d = record
        .current()
        .ok_or_else(|| fail("assistant_off", DesignationRefusal::Off.to_string()))?;
    if d.device == to {
        return Err(fail(
            "assistant_there",
            format!("the assistant is on {} already", w.name(&to)),
        ));
    }
    let account = match ctx.f.account.trim() {
        "" => d.account.clone(),
        a => a.to_string(),
    };
    let harness = runs_there(
        ctx,
        &w,
        &to,
        &account,
        harness_named(ctx, Some(d)).as_deref(),
    )?;
    // Every machine in the reach now stays in it.
    let mut named = named(ctx, &w, &to)?;
    named.extend(d.reach.iter().cloned());
    let reach = designation::reach(&w.machines, &named);
    show_reach(ctx, &w, &reach, &to, &account, harness.as_deref());
    yes(
        ctx,
        &format!(
            "Move the assistant from {} to {}? Plans in flight are cancelled.",
            w.name(&d.device),
            w.name(&to)
        ),
    )?;
    let want = Designate {
        device: to,
        account,
        harness,
        reach: reach.devices(),
        brief: record.brief_time().unwrap_or(&d.brief).to_string(),
    };
    let now = jiff::Timestamp::now();
    let (written, turned) = w.write(|r| designation::move_to(r, &want, record.epoch, now))?;
    report(ctx, &w, &written, turned)
}

/// `gruntas assistant resume` (D14): a cap pause lifted, the epoch kept.
pub(super) fn resume(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "resume")?;
    no_args(args, "resume")?;
    let w = World::load(ctx, "gruntas assistant resume", false)?;
    // Never before the pause it lifts, whatever this machine's clock says.
    let record = w.read()?;
    let since = pause(&w, &record).and_then(|p| p.since.parse::<jiff::Timestamp>().ok());
    let now = since.map_or_else(jiff::Timestamp::now, |s| s.max(jiff::Timestamp::now()));
    let (written, turned) = w.write(|r| designation::resume(r, now))?;
    report(ctx, &w, &written, turned)
}

/// `gruntas ok <plan>` (D11): the stored steps of a plan Gruntas proposed,
/// printed from the notebook (never text a run rendered), a yes asked, and
/// their hashes written into the assistant record with the time and the
/// current epoch, signed by this device. Refused off a terminal before
/// anything is read, and when another device changed the epoch since the
/// steps were shown, so a yes never approves under an epoch it did not see.
pub(super) fn ok(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    super::chain::need_person(ctx, "gruntas ok", false)?;
    let [plan] = args else {
        return Err(Problem::new(
            "missing_argument",
            "Pass the plan to approve, as Gruntas gave it",
        )
        .fix("Like this", "gruntas ok <plan>")
        .into());
    };
    let w = World::load(ctx, "gruntas ok", false)?;
    let record = w.read()?;
    let refused = |r: plans::ApproveRefusal| fail(r.code(), r.to_string());
    if record.current().is_none() {
        return Err(refused(plans::ApproveRefusal::Off));
    }
    // Held to its writer, the designated device under the current epoch;
    // `w.at()`'s floor is the assistant record's revision, not the
    // notebook's.
    let notebook = match w.store().get(RecordKind::Notebook, 0) {
        Ok(Fetched::Record(row)) => {
            open_notebook(
                &row,
                &OpenRecord {
                    seen: None,
                    ..w.at()
                },
                &record,
                false,
            )
            .map_err(|r| fail(r.code(), r.to_string()))?
            .record
        }
        Ok(_) => {
            return Err(refused(plans::ApproveRefusal::NoPlan {
                plan: plan.clone(),
            }));
        }
        Err(e) => {
            return Err(fail(
                "records_unreachable",
                format!("the notebook could not be read: {}", e.message),
            ));
        }
    };
    let shown = plans::proposed(&notebook, plan, jiff::Timestamp::now())
        .map_err(refused)?
        .clone();
    let _ = write!(ctx.io.stderr, "{}", plans::show(&shown, &|d| w.name(d)));
    yes(ctx, "Run these steps? Each runs once, within 30 minutes.")?;
    // The yes is what starts the 30 minutes, and a proposal that lapsed
    // while the question waited is approved by none.
    let now = jiff::Timestamp::now();
    plans::proposed(&notebook, plan, now).map_err(refused)?;
    let seen = record.epoch;
    let me = w.k.device;
    let signing = w.k.signing()?;
    let at = w.at();
    let store = w.store();
    let writer = Writer {
        store: &store,
        at: &at,
        me: &w.k.device,
        signing: &signing,
    };
    let approve = |r: &AssistantRecord| {
        match r.epoch == seen {
        true => plans::approve(r, &shown, &me, now).map(|r| (r, ())).map_err(|e| fail(e.code(), e.to_string())),
        false => Err(Problem::new("record_changed", format!("The assistant record changed on another machine while the steps were shown (epoch {seen} is now {}), so nothing was approved", r.epoch))
            .fix("Approve it again", format!("gruntas ok {}", super::sync::printable(&shown.id)))
            .into()),
    }
    };
    let (written, ()) = designation::update(&writer, approve).map_err(|e| match e {
        UpdateError::Refused(e) => e,
        UpdateError::Record(r) => fail(r.code(), r.to_string()),
        UpdateError::Store(_) => fail("records_unreachable", e.to_string()),
        UpdateError::Conflict { .. } => fail("record_conflict", e.to_string()),
    })?;
    let n = shown.steps.len();
    let text = format!(
        "Plan {} is approved: Gruntas runs its {n} step{} once each, until {}.",
        super::sync::printable(&shown.id),
        if n == 1 { "" } else { "s" },
        now.checked_add(jiff::SignedDuration::from_secs(
            gruntas_client::assistant::PLAN_SECONDS
        ))
        .unwrap_or(now)
        .strftime("%H:%M UTC")
    );
    say(
        ctx,
        &text,
        json!({ "plan": shown.id, "steps": shown.hashes(), "approvedAt": now.to_string(), "epoch": written.record.epoch }),
    )
}

/// What a change did, said.
fn report(ctx: &mut Ctx, w: &World, r: &AssistantRecord, turned: Turned) -> Result<(), Error> {
    let data = view(w, r, None);
    let text = match (turned, r.current()) {
        (Turned::Off, _) | (_, None) => format!(
            "The assistant is off (epoch {}). Every machine refuses its actions once it reads this, within a presence refresh; one offline, on its return.",
            r.epoch
        ),
        (Turned::On, Some(d)) => format!(
            "The assistant is on {} (epoch {}), on account {}, its lease ending {}. Gruntas starts in shadow mode.",
            w.name(&d.device),
            r.epoch,
            super::sync::printable(&d.account),
            lease_end(d)
        ),
        (Turned::Renewed, Some(d)) => format!(
            "The assistant's lease is renewed: it ends {}. The epoch is unchanged ({}).",
            lease_end(d),
            r.epoch
        ),
        (Turned::Moved, Some(d)) => format!(
            "The assistant is moving to {} (epoch {}): plans in flight are cancelled, and the old machine stops once it reads this.",
            w.name(&d.device),
            r.epoch
        ),
        (Turned::Resumed, Some(_)) => format!(
            "The assistant's runs resume once its machine reads this. The epoch is unchanged ({}).",
            r.epoch
        ),
    };
    say(ctx, &text, data)
}

fn say(ctx: &mut Ctx, text: &str, data: serde_json::Value) -> Result<(), Error> {
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, data, text.to_string())
}

/// The assistant's state as `gruntas assistant` and its JSON show it.
fn view(
    w: &World,
    r: &AssistantRecord,
    pause: Option<&gruntas_client::assistant::Pause>,
) -> serde_json::Value {
    match r.current() {
        None => json!({ "on": false, "epoch": r.epoch }),
        Some(d) => json!({
            "on": true,
            "epoch": r.epoch,
            "machine": w.name(&d.device),
            "device": d.device,
            "account": d.account,
            "mode": if r.rules.is_empty() { "shadow" } else { "rules" },
            "rules": r.rules.len(),
            "leaseStart": d.lease_start,
            "leaseEnds": designation::lease_lapses(d).map(|t| t.to_string()),
            "reach": d.reach.iter().map(|m| w.name(m)).collect::<Vec<_>>(),
            "brief": r.brief_time(),
            "wrap": r.wrap_at,
            "paused": pause.map(|p| json!({ "reason": p.reason, "since": p.since })),
        }),
    }
}

/// The line `gruntas assistant` and `gruntas status` show (D15): its
/// machine, account, mode, lease and pause.
fn line(
    w: &World,
    r: &AssistantRecord,
    pause: Option<&gruntas_client::assistant::Pause>,
) -> String {
    let Some(d) = r.current() else {
        return "The assistant: off".into();
    };
    let mode = match r.rules.len() {
        0 => "shadow mode".to_string(),
        1 => "answering by 1 rule".to_string(),
        n => format!("answering by {n} rules"),
    };
    let lapsed = designation::lease_lapses(d).is_none_or(|t| t <= jiff::Timestamp::now());
    let lease = if lapsed {
        "lease lapsed: renew it there with gruntas assistant on".to_string()
    } else {
        format!("lease to {}", lease_end(d))
    };
    let paused = match pause {
        Some(p) => format!(
            " · paused ({}): gruntas assistant resume lifts it",
            match p.reason {
                gruntas_client::assistant::PauseReason::Runs => "the day's runs reached their cap",
                gruntas_client::assistant::PauseReason::RuleAnswers =>
                    "the day's rule answers reached their cap",
                gruntas_client::assistant::PauseReason::Other => "a cap",
            }
        ),
        None => String::new(),
    };
    let times = format!(
        "brief {} · wrap {}",
        super::sync::printable(r.brief_time().unwrap_or(&d.brief)),
        r.wrap_at
            .as_deref()
            .map_or_else(|| "off".to_string(), super::sync::printable)
    );
    format!(
        "The assistant: on {} · {} · {mode} · {lease} · {times}{paused}",
        w.name(&d.device),
        super::sync::printable(&d.account)
    )
}

/// The notebook as the designated device wrote it under `r`'s current
/// epoch (with `adopting`, or the one before's, which a new writer takes
/// over): none before it was written, or when the only one is a
/// superseded designation's (signed, but not the writer's now); why, when
/// it does not open here. It is held to the notebook revision this machine
/// accepted, not the assistant record's.
fn notebook(
    w: &World,
    r: &AssistantRecord,
    adopting: bool,
) -> Result<Option<gruntas_client::assistant::Notebook>, Error> {
    let row = match w.store().get(RecordKind::Notebook, 0) {
        Ok(Fetched::Record(row)) => row,
        Ok(_) => return Ok(None),
        Err(e) => {
            return Err(fail(
                "records_unreachable",
                format!(
                    "the assistant's notebook could not be read: {}: {}",
                    e.code, e.message
                ),
            ));
        }
    };
    let at = OpenRecord {
        seen: Some(w.seen_notebook).filter(|&s| s > 0),
        ..w.at()
    };
    match open_notebook(&row, &at, r, adopting) {
        Ok(o) => Ok(Some(o.record)),
        // Signed by one of the person's devices, but not by the writer now:
        // no notebook yet. A forged or unverifiable one stays an error.
        Err(gruntas_client::assistant::RecordRefusal::WrongSigner { .. })
            if gruntas_client::assistant::open_record::<gruntas_client::assistant::Notebook>(
                &row.sealed,
                &at,
            )
            .is_ok() =>
        {
            Ok(None)
        }
        Err(why) => Err(fail(
            why.code(),
            format!("the assistant's notebook does not open here: {why}"),
        )),
    }
}

/// The notebook's pause, if the designated device wrote one (or the one
/// before it, in the notebook a new machine takes over, as `gruntas brief`
/// reads it) and no `resume` since lifted it.
fn pause(w: &World, r: &AssistantRecord) -> Option<gruntas_client::assistant::Pause> {
    notebook(w, r, true)
        .ok()??
        .pause
        .filter(|p| !designation::pause_lifted(p, r))
}

/// `gruntas assistant`: the assistant's state.
pub(super) fn show(ctx: &mut Ctx) -> Result<(), Error> {
    // The machines' announcements name those needing an update; without
    // them, the state alone.
    let w = World::load(ctx, "gruntas assistant", true)
        .or_else(|_| World::load(ctx, "gruntas assistant", false))?;
    let r = w.read()?;
    let p = pause(&w, &r);
    let mut text = line(&w, &r, p.as_ref());
    let mut data = view(&w, &r, p.as_ref());
    if let Some(d) = r.current() {
        let stale = outdated(&w, &d.reach);
        for l in &stale {
            text += &format!("\n{l}");
        }
        data["outdated"] = json!(
            d.reach
                .iter()
                .filter(|m| w.outdated.contains(m))
                .map(|m| w.name(m))
                .collect::<Vec<_>>()
        );
    }
    say(ctx, &text, data)
}

/// The line `gruntas status` adds, and its JSON, once the assistant was
/// ever turned on and its record reads here: nothing for a person who never
/// used it.
pub(super) fn status_line(ctx: &Ctx) -> Option<(String, serde_json::Value)> {
    let w = World::load(ctx, "gruntas status", false).ok()?;
    let r = w.stored().ok()??;
    let p = pause(&w, &r);
    Some((line(&w, &r, p.as_ref()), view(&w, &r, p.as_ref())))
}
