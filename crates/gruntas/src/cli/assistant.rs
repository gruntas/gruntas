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
//! The record is read and written through `gruntas_client::assistant`'s
//! `RecordStore`: the registry's person-scoped records once this build
//! reaches them (AS03), and in the debug build's tests a directory
//! (`GRUNTAS_TEST_RECORDS`).

use super::synced::{keys, signed, Keys};
use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::assistant::designation::{self, Designate, DesignationRefusal, Machine, Reach, Turned, UpdateError, Writer};
use gruntas_client::assistant::{open_notebook, AssistantRecord, Fetched, OpenRecord, RecordKind, RecordStore, DEFAULT_BRIEF};
use gruntas_client::device_chain::Kind;
use gruntas_client::e2e::DeviceId;
use serde_json::json;

/// What every subcommand works with: this machine's keys, the person, the
/// machines on the device list with their announced `steer`, and the store.
struct World {
    k: Keys,
    person: String,
    machines: Vec<Machine>,
    store: Box<dyn RecordStore>,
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
        let steer: Vec<(String, Option<gruntas_client::presence::Steer>)> = presences
            .into_iter()
            .filter_map(|p| {
                let d = DeviceId::parse(&p.device)?;
                gruntas_client::presence::open(&p.sealed, &d, &k.user, &k.chain).ok().map(|a| (a.device, a.steer))
            })
            .collect();
        let machines = k
            .chain
            .devices()
            .iter()
            .filter(|d| d.kind == Kind::Device)
            .map(|d| {
                let device = d.id().to_string();
                let steer = steer.iter().find(|(id, _)| *id == device).and_then(|(_, s)| *s);
                Machine { device, name: d.name.clone(), steer }
            })
            .collect();
        let store = store(ctx, &k)?;
        Ok(World { k, person, machines, store })
    }

    fn me(&self) -> String {
        self.k.device.to_string()
    }

    fn at(&self) -> OpenRecord<'_> {
        OpenRecord { person: &self.person, keys: &self.k.user, chain: &self.k.chain, seen: None }
    }

    fn name(&self, device: &str) -> String {
        self.machines.iter().find(|m| m.device == device).map_or_else(|| format!("device {}", super::sync::printable(&device.chars().take(8).collect::<String>())), |m| super::sync::printable(&m.name))
    }

    /// The machine `given` names: its name (any case), or 8 or more
    /// characters of its device id.
    fn machine(&self, given: &str) -> Result<&Machine, Error> {
        let g = given.trim();
        let by_name: Vec<&Machine> = self.machines.iter().filter(|m| m.name.eq_ignore_ascii_case(g)).collect();
        let found: Vec<&Machine> = if by_name.is_empty() && g.len() >= 8 { self.machines.iter().filter(|m| m.device.starts_with(&g.to_ascii_lowercase())).collect() } else { by_name };
        match found.as_slice() {
            [one] => Ok(one),
            [] => Err(fail("machine_unknown", format!("no machine of yours is called {:?} — `gruntas machines` lists them", g.escape_debug().to_string()))),
            _ => Err(fail("machine_ambiguous", format!("{:?} names more than one of your machines — give 8 or more characters of its id", g.escape_debug().to_string()))),
        }
    }

    /// The record, none when none was ever written.
    fn stored(&self) -> Result<Option<AssistantRecord>, Error> {
        designation::read::<DesignationRefusal>(&*self.store, &self.at()).map(|o| o.map(|o| o.record)).map_err(update_error)
    }

    fn read(&self) -> Result<AssistantRecord, Error> {
        self.stored().map(Option::unwrap_or_default)
    }

    fn write(&self, change: impl FnMut(&AssistantRecord) -> Result<(AssistantRecord, Turned), DesignationRefusal>) -> Result<(AssistantRecord, Turned), Error> {
        let signing = self.k.signing()?;
        let at = self.at();
        designation::update(&Writer { store: &*self.store, at: &at, me: &self.k.device, signing: &signing }, change).map(|(o, t)| (o.record, t)).map_err(update_error)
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

/// Whether `store` has somewhere to read: asked first where a failure
/// would only cost calls for nothing.
fn reachable(ctx: &Ctx) -> bool {
    cfg!(debug_assertions) && !ctx.env("GRUNTAS_TEST_RECORDS").trim().is_empty()
}

/// Where the assistant record is kept, as this machine reaches it.
fn store(ctx: &Ctx, k: &Keys) -> Result<Box<dyn RecordStore>, Error> {
    #[cfg(debug_assertions)]
    {
        let dir = ctx.env("GRUNTAS_TEST_RECORDS");
        if !dir.trim().is_empty() {
            return Ok(Box::new(test_store::Dir { dir: dir.into(), device: k.device.to_string() }));
        }
    }
    let _ = (ctx, k);
    Err(fail("not_yet", "this gruntas cannot reach the assistant record on the registry yet (AS03)"))
}

/// Refused off a terminal (D13): nothing is read or written.
fn person(ctx: &Ctx, what: &str) -> Result<(), Error> {
    super::chain::need_person(ctx, &format!("`gruntas assistant {what}`"), false)
}

fn yes(ctx: &mut Ctx, question: &str) -> Result<(), Error> {
    if matches!(super::chain::ask_key(ctx, &format!("{question} [y/N]"), &[]).as_str(), "y" | "yes") {
        return Ok(());
    }
    Err(fail("selection_cancelled", "not confirmed, so nothing was changed"))
}

fn no_args(args: &[String], what: &str) -> Result<(), Error> {
    match args.first() {
        Some(extra) => Err(fail("bad_argument", format!("`gruntas assistant {what}` takes no {:?}", extra.escape_debug().to_string()))),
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
    designation::lease_lapses(d).map_or_else(|| "now (its start does not read)".into(), |t| t.strftime("%Y-%m-%d %H:%M UTC").to_string())
}

/// The reach as `on` and `move` show it before asking.
fn show_reach(ctx: &mut Ctx, w: &World, reach: &Reach, designated: &str, account: &str) {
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
        let notes = if notes.is_empty() { String::new() } else { format!("  ({})", notes.join(", ")) };
        out += &format!("  {}{notes}\n", super::sync::printable(&m.name));
    }
    if !reach.skipped.is_empty() {
        out += "Left out, refusing everything the assistant sends them:\n";
        for (m, why) in &reach.skipped {
            out += &format!("  {}  {why}; add it with --include {}\n", super::sync::printable(&m.name), super::sync::printable(&m.name));
        }
    }
    out += &format!("Runs use the usage of account {} on {}.\n", super::sync::printable(account), w.name(designated));
    let _ = write!(ctx.io.stderr, "{out}");
}

/// `gruntas assistant on [--host <machine>] [--account <account>] [--brief
/// <time>] [--include <machine>]…` (D13).
pub(super) fn on(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "on")?;
    no_args(args, "on")?;
    let w = World::load(ctx, "gruntas assistant on", true)?;
    let me = w.me();
    let host = if ctx.f.host.trim().is_empty() { me.clone() } else { w.machine(&ctx.f.host)?.device.clone() };
    let record = w.read()?;
    let current = record.current();
    // From any terminal, naming the designated machine (itself, or with
    // --host): a renewal, keeping the epoch.
    let renewing = current.is_some_and(|d| d.device == host);
    if let Some(d) = current.filter(|_| !renewing) {
        let r = DesignationRefusal::AlreadyOn { device: d.device.clone() };
        let name = w.name(&d.device);
        return Err(fail(r.code(), format!("the assistant is on {name}: renew it with `gruntas assistant on --host {name}`, or move it with `gruntas assistant move <machine>`")));
    }
    let last = record.designation.as_ref();
    let account = match ctx.f.account.trim() {
        "" => last.map(|d| d.account.clone()).ok_or_else(|| fail("missing_argument", "pass the account the assistant's runs use: `gruntas assistant on --account claude:work`"))?,
        a => a.to_string(),
    };
    let brief = match ctx.f.brief.trim() {
        "" => last.map_or_else(|| DEFAULT_BRIEF.to_string(), |d| d.brief.clone()),
        b => b.to_string(),
    };
    designation::brief_time(&brief).map_err(|r| fail(r.code(), r.to_string()))?;
    // A renewal keeps every machine in the reach now: it never shrinks it.
    let mut named = named(ctx, &w, &host)?;
    named.extend(current.filter(|_| renewing).map(|d| d.reach.clone()).unwrap_or_default());
    let reach = designation::reach(&w.machines, &named);
    show_reach(ctx, &w, &reach, &host, &account);
    let question = match current {
        Some(d) if renewing => {
            let since = d.lease_start.parse::<jiff::Timestamp>().map_or_else(|_| d.lease_start.clone(), |t| t.strftime("%Y-%m-%d").to_string());
            format!("The assistant has been on since {since} on {}, its lease ending {}. Keep it on for 30 more days?", w.name(&d.device), lease_end(d))
        }
        _ => {
            let _ = writeln!(ctx.io.stderr, "It starts in shadow mode: Gruntas recommends and keeps score, and answers nothing until you accept a rule.");
            "Turn the assistant on?".to_string()
        }
    };
    yes(ctx, &question)?;
    let want = Designate { device: host, account, reach: reach.devices(), brief };
    let now = jiff::Timestamp::now();
    let (written, turned) = w.write(|r| designation::turn_on(r, &want, record.epoch, now))?;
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
    let writer = Writer { store: &*w.store, at: &at, me: &w.k.device, signing: &signing };
    match designation::update(&writer, designation::turn_off) {
        Ok((written, turned)) => report(ctx, &w, &written.record, turned),
        Err(UpdateError::Refused(DesignationRefusal::Off)) => match w.stored()? {
            Some(r) => say(ctx, "The assistant is off already.", json!({ "on": false, "epoch": r.epoch })),
            None => say(ctx, "No assistant record was found: the assistant was never turned on.", json!({ "on": false, "epoch": 0 })),
        },
        // The record no longer opens here: stopping must not depend on it.
        Err(UpdateError::Record(why)) => {
            let (written, replaced) = designation::overwrite_off(&writer).map_err(update_error)?;
            let _ = writeln!(ctx.io.stderr, "The assistant record at revision {replaced} does not open here ({why}); it was replaced with one that has the assistant off. Its rules and focus are gone.");
            report(ctx, &w, &written.record, Turned::Off)
        }
        Err(e) => Err(update_error(e)),
    }
}

/// `gruntas assistant move <machine> [--account <account>] [--include
/// <machine>]…` (D13).
pub(super) fn move_to(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    person(ctx, "move")?;
    let [target] = args else { return Err(fail("missing_argument", "pass the machine to move the assistant to: `gruntas assistant move <machine>`")) };
    let w = World::load(ctx, "gruntas assistant move", true)?;
    let to = w.machine(target)?.device.clone();
    let record = w.read()?;
    let d = record.current().ok_or_else(|| fail("assistant_off", DesignationRefusal::Off.to_string()))?;
    if d.device == to {
        return Err(fail("assistant_there", format!("the assistant is on {} already", w.name(&to))));
    }
    let account = match ctx.f.account.trim() {
        "" => d.account.clone(),
        a => a.to_string(),
    };
    // Every machine in the reach now stays in it.
    let mut named = named(ctx, &w, &to)?;
    named.extend(d.reach.iter().cloned());
    let reach = designation::reach(&w.machines, &named);
    show_reach(ctx, &w, &reach, &to, &account);
    yes(ctx, &format!("Move the assistant from {} to {}? Plans in flight are cancelled.", w.name(&d.device), w.name(&to)))?;
    let want = Designate { device: to, account, reach: reach.devices(), brief: d.brief.clone() };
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

/// What a change did, said.
fn report(ctx: &mut Ctx, w: &World, r: &AssistantRecord, turned: Turned) -> Result<(), Error> {
    let data = view(w, r, None);
    let text = match (turned, r.current()) {
        (Turned::Off, _) | (_, None) => format!("The assistant is off (epoch {}). Every machine refuses its actions once it reads this, within a presence refresh; one offline, on its return.", r.epoch),
        (Turned::On, Some(d)) => format!("The assistant is on {} (epoch {}), on account {}, its lease ending {}. Gruntas starts in shadow mode.", w.name(&d.device), r.epoch, super::sync::printable(&d.account), lease_end(d)),
        (Turned::Renewed, Some(d)) => format!("The assistant's lease is renewed: it ends {}. The epoch is unchanged ({}).", lease_end(d), r.epoch),
        (Turned::Moved, Some(d)) => format!("The assistant is moving to {} (epoch {}): plans in flight are cancelled, and the old machine stops once it reads this.", w.name(&d.device), r.epoch),
        (Turned::Resumed, Some(_)) => format!("The assistant's runs resume once its machine reads this. The epoch is unchanged ({}).", r.epoch),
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
fn view(w: &World, r: &AssistantRecord, pause: Option<&gruntas_client::assistant::Pause>) -> serde_json::Value {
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
            "paused": pause.map(|p| json!({ "reason": p.reason, "since": p.since })),
        }),
    }
}

/// The line `gruntas assistant` and `gruntas status` show (D15): its
/// machine, account, mode, lease and pause.
fn line(w: &World, r: &AssistantRecord, pause: Option<&gruntas_client::assistant::Pause>) -> String {
    let Some(d) = r.current() else { return "The assistant: off".into() };
    let mode = match r.rules.len() {
        0 => "shadow mode".to_string(),
        1 => "answering by 1 rule".to_string(),
        n => format!("answering by {n} rules"),
    };
    let lapsed = designation::lease_lapses(d).is_none_or(|t| t <= jiff::Timestamp::now());
    let lease = if lapsed { "lease lapsed: renew with `gruntas assistant on` there".to_string() } else { format!("lease to {}", lease_end(d)) };
    let paused = match pause {
        Some(p) => format!(" · paused ({}): `gruntas assistant resume` lifts it", match p.reason {
            gruntas_client::assistant::PauseReason::Runs => "the day's runs reached their cap",
            gruntas_client::assistant::PauseReason::RuleAnswers => "the day's rule answers reached their cap",
            gruntas_client::assistant::PauseReason::Other => "a cap",
        }),
        None => String::new(),
    };
    format!("The assistant: on {} · {} · {mode} · {lease}{paused}", w.name(&d.device), super::sync::printable(&d.account))
}

/// The notebook's pause, if the designated device wrote one under the
/// current epoch and no `resume` since lifted it.
fn pause(w: &World, r: &AssistantRecord) -> Option<gruntas_client::assistant::Pause> {
    let Ok(Fetched::Record(row)) = w.store.get(RecordKind::Notebook, 0) else { return None };
    let opened = open_notebook(&row, &w.at(), r, false).ok()?;
    opened.record.pause.filter(|p| !designation::pause_lifted(p, r))
}

/// `gruntas assistant`: the assistant's state.
pub(super) fn show(ctx: &mut Ctx) -> Result<(), Error> {
    let w = World::load(ctx, "gruntas assistant", false)?;
    let r = w.read()?;
    let p = pause(&w, &r);
    let text = line(&w, &r, p.as_ref());
    say(ctx, &text, view(&w, &r, p.as_ref()))
}

/// The line `gruntas status` adds, and its JSON, when the record can be
/// read here.
pub(super) fn status_line(ctx: &Ctx) -> Option<(String, serde_json::Value)> {
    if !reachable(ctx) {
        return None;
    }
    let w = World::load(ctx, "gruntas status", false).ok()?;
    let r = w.read().ok()?;
    let p = pause(&w, &r);
    Some((line(&w, &r, p.as_ref()), view(&w, &r, p.as_ref())))
}

/// The debug build's stand-in for the registry's records: one file per
/// kind in a directory, written only against the revision it holds, as
/// the registry writes (`gruntas_client::assistant::wire`).
#[cfg(debug_assertions)]
mod test_store {
    use gruntas_client::assistant::{Fetched, PutError, RecordKind, RecordStore, StoreRefusal, Stored};
    use std::path::PathBuf;

    pub(super) struct Dir {
        pub(super) dir: PathBuf,
        pub(super) device: String,
    }

    impl Dir {
        fn file(&self, kind: RecordKind) -> PathBuf {
            self.dir.join(format!("{}.json", kind.wire()))
        }

        fn row(&self, kind: RecordKind) -> Result<Option<Stored>, String> {
            let raw = match std::fs::read(self.file(kind)) {
                Ok(raw) => raw,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.to_string()),
            };
            let v: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
            let sealed = gruntas_client::e2e::unhex(v["sealed"].as_str().unwrap_or_default()).ok_or("not hex")?;
            Ok(Some(Stored { revision: v["revision"].as_u64().unwrap_or(0), device: v["device"].as_str().map(String::from), sealed }))
        }
    }

    impl RecordStore for Dir {
        fn put(&self, kind: RecordKind, sealed: &[u8], revision: u64, replaces: u64) -> Result<Stored, PutError> {
            let refused = |e: String| PutError::Refused(StoreRefusal { code: "io".into(), message: e });
            let stored = self.row(kind).map_err(refused)?.map_or(0, |r| r.revision);
            if stored != replaces {
                return Err(PutError::Conflict { stored });
            }
            let row = serde_json::json!({ "revision": revision, "device": self.device, "sealed": gruntas_client::e2e::hex(sealed) });
            std::fs::create_dir_all(&self.dir).map_err(|e| refused(e.to_string()))?;
            std::fs::write(self.file(kind), row.to_string()).map_err(|e| refused(e.to_string()))?;
            Ok(Stored { revision, device: Some(self.device.clone()), sealed: sealed.to_vec() })
        }

        fn get(&self, kind: RecordKind, known: u64) -> Result<Fetched, StoreRefusal> {
            Ok(match self.row(kind).map_err(|e| StoreRefusal { code: "io".into(), message: e })? {
                None => Fetched::Absent,
                Some(r) if r.revision <= known => Fetched::Unchanged,
                Some(r) => Fetched::Record(r),
            })
        }
    }
}
