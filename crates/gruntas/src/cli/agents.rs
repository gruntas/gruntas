//! `gruntas status [project]` (once `gruntas agents`, still routed) and `gruntas ping <machine|session>` (R-STA-7,
//! D5, D10): the status layer, read from this device.
//!
//! - `agents`: every machine's sessions, from the central store's sealed
//!   session records where it publishes them and its sealed status board
//!   where not (`sync::status_store::read`, central state D22: such a
//!   machine "needs updating to show here live"; one whose head is not
//!   fresh is "Last known <age> ago"), as a tree by project, machine and
//!   parent session; each session with
//!   its A2A state, its health, how long it has been quiet and its summary.
//!   A machine is `SERVING` while its presence is live and `UNKNOWN` once it
//!   lapsed (D4). "Quiet for" is the board's publish time less the session's
//!   last activity, plus the time since this device received the board, so
//!   no two machines' clocks are compared (D6). `--json` is the same tree.
//! - `ping`: a `ping` host command to the machine's daemon, which answers
//!   with an empty `pong` (MCP's `ping`): "answered in N s", which includes
//!   the target's presence refresh (up to 10 s), so it is a liveness check,
//!   not a latency. A session is found on the boards, and its machine
//!   pinged; the answer adds its health and last activity. A machine whose
//!   presence lapsed is `UNKNOWN`, said at once with nothing sent.

use super::Ctx;
use super::sync::printable;
use super::synced::{Keys, command_id, find_device, keys, signed, unreachable};
use crate::output::Format;
use gruntas_api::{Client, Error, fail};
use gruntas_client::host_command::{self, HostAnswer, HostCommand, SessionPing};
use gruntas_client::status::{self, Board, Health, Task, TaskState};
use gruntas_harness::sync::status_store;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How long `ping` waits for the answer: a host sees a command within one
/// 10 s presence refresh.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const ANSWER_EVERY: std::time::Duration = std::time::Duration::from_millis(250);
/// Why a machine that announces the store has no change log there.
const NONE_YET: &str = "it publishes to your store, but the store served none of its records: it may have just started, or the registry withheld them";
/// The project a session with none is listed under.
const NO_PROJECT: &str = "(no project)";

/// One machine's board as read: the machine's name on the device list, its
/// health, and the board with when it was received.
pub(crate) struct Machine {
    pub(crate) device: String,
    pub(crate) name: String,
    pub(crate) health: Health,
    pub(crate) board: Board,
    pub(crate) received_at: jiff::Timestamp,
    /// Read from the central store (central state D22), not its board.
    pub(crate) live: Option<status_store::Live>,
    /// Read through its board, and it does not announce the store: it
    /// needs updating to show live.
    pub(crate) needs_update: bool,
    /// What its head caught, and its records refused.
    pub(crate) reports: Vec<String>,
    /// Its change log, read from the store (central state D21): the
    /// segments its head names, or why a machine that announces the store
    /// has none there. None: it is asked for its changes.
    pub(crate) changes: Option<Result<Vec<host_command::Change>, String>>,
}

/// A device whose board did not open: its id, its name and why.
pub(crate) type Unopened = (String, String, String);

/// What a read saw: the machines, the devices whose board did not open,
/// and what was said of the read as a whole.
pub(crate) type Seen = (Vec<Machine>, Vec<Unopened>, Vec<String>);

/// Every machine's sessions, read from the central store where it
/// publishes there and through its board where not (`status_store::read`,
/// its cache in gruntas's home); the devices whose board did not open; and
/// what was said of the read as a whole.
fn read(ctx: &Ctx, k: &Keys, what: &str) -> Result<(Client, Seen), Error> {
    let api = signed(ctx, k, what)?;
    let mut machines = Vec::new();
    let mut unopened = Vec::new();
    let cache = super::chain::home(ctx)
        .ok()
        .map(|h| h.join(status_store::CACHE_FILE));
    let reading = status_store::read(&status_store::Reader {
        api: &api,
        keys: &k.user,
        chain: &k.chain,
        cache: cache.as_deref(),
    })?;
    for r in reading.machines {
        let name = name_of(k, &r.device);
        let health = match &r.live {
            Some(l) => {
                if l.fresh {
                    Health::Serving
                } else {
                    Health::Unknown
                }
            }
            None => {
                if r.online {
                    Health::Serving
                } else {
                    Health::Unknown
                }
            }
        };
        match r.board {
            Ok(board) => {
                let changes = r.changes.map(Ok).or_else(|| {
                    reading
                        .capable
                        .contains(&r.device.to_ascii_lowercase())
                        .then(|| Err(NONE_YET.to_string()))
                });
                machines.push(Machine {
                    health,
                    device: r.device,
                    name,
                    board,
                    received_at: r.received_at,
                    live: r.live,
                    needs_update: r.needs_update,
                    reports: r.reports,
                    changes,
                });
            }
            Err(e) => unopened.push((r.device, name, e)),
        }
    }
    machines.sort_by(|a, b| a.name.cmp(&b.name).then(a.device.cmp(&b.device)));
    Ok((api, (machines, unopened, reading.notes)))
}

/// What a person reads beside the tree: each machine still read through
/// its board that needs updating, what each machine's head caught, and
/// the notes on the read.
pub(crate) fn said(machines: &[Machine], notes: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = machines
        .iter()
        .filter(|m| m.needs_update)
        .map(|m| format!("{} needs updating to show here live", printable(&m.name)))
        .collect();
    lines.extend(machines.iter().flat_map(|m| {
        m.reports
            .iter()
            .map(move |r| format!("{}: {}", printable(&m.name), printable(r)))
    }));
    lines.extend(notes.iter().map(|n| printable(n)));
    lines
}

/// "Last known <age> ago" for a machine read from the store whose head is
/// not fresh (central state D8, R-CST-7), as of `now`.
pub(crate) fn last_known(m: &Machine, now: jiff::Timestamp) -> Option<jiff::SignedDuration> {
    let l = m.live.as_ref().filter(|l| !l.fresh)?;
    let at = l
        .head_received_at
        .or_else(|| l.sessions.values().map(|(_, at)| *at).max())?;
    Some(now.duration_since(at).max(jiff::SignedDuration::ZERO))
}

/// A device's name on the verified list, else its id.
fn name_of(k: &Keys, device: &str) -> String {
    k.chain
        .devices()
        .iter()
        .find(|d| d.id().to_string().eq_ignore_ascii_case(device))
        .map_or_else(|| device.to_string(), |d| printable(&d.name))
}

/// A2A's state as a person reads it: `TASK_STATE_INPUT_REQUIRED` is
/// `input-required`.
pub(crate) fn state_word(s: TaskState) -> String {
    let v = serde_json::to_value(s).ok();
    let wire = v
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or("TASK_STATE_UNSPECIFIED");
    wire.trim_start_matches("TASK_STATE_")
        .to_ascii_lowercase()
        .replace('_', "-")
}

fn health_word(h: Health) -> &'static str {
    match h {
        Health::Serving => "SERVING",
        Health::NotServing => "NOT_SERVING",
        Health::Unknown => "UNKNOWN",
    }
}

/// A span as "42s", "3m", "2h" or "1d".
pub(crate) fn span(d: jiff::SignedDuration) -> String {
    let s = d.as_secs().max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// "  Last known 3m ago" after a machine's line in the tree, for one whose
/// head is not fresh.
pub(crate) fn last_known_words(m: &Value) -> String {
    m["lastKnownSeconds"]
        .as_i64()
        .map(|s| {
            format!(
                "  Last known {} ago",
                span(jiff::SignedDuration::from_secs(s))
            )
        })
        .unwrap_or_default()
}

fn project_of(t: &Task) -> String {
    t.metadata
        .gruntas
        .project
        .as_ref()
        .map_or_else(|| NO_PROJECT.to_string(), |p| p.value.clone())
}

/// `gruntas status [project]`.
pub(super) fn agents(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let only = match args {
        [] => None,
        [p] => Some(
            gruntas_client::presence::normalise_origin(p).unwrap_or_else(|| p.trim().to_string()),
        ),
        _ => {
            return Err(fail(
                "bad_args",
                "`gruntas status` takes at most one project, e.g. gruntas status github.com/acme/app",
            ));
        }
    };
    let k = keys(ctx)?;
    let (_, (machines, unopened, notes)) = read(ctx, &k, "gruntas status")?;
    let (tree, n) = tree(&machines, only.as_deref(), jiff::Timestamp::now());
    let unopened_json: Vec<Value> = unopened
        .iter()
        .map(|(d, n, e)| json!({"device": d, "name": n, "error": e}))
        .collect();
    let assistant = if only.is_none() {
        super::assistant::status_line(ctx)
    } else {
        None
    };
    let said = said(&machines, &notes);
    if ctx.format != Format::Human {
        return super::sessions::emit_data(
            ctx,
            json!({"projects": tree, "unopened": unopened_json, "said": said, "assistant": assistant.map(|(_, v)| v)}),
            format!("{n} agents"),
        );
    }
    let out = &mut *ctx.io.stdout;
    for p in &tree {
        let _ = writeln!(
            out,
            "{}",
            printable(p["project"].as_str().unwrap_or_default())
        );
        for m in p["machines"].as_array().into_iter().flatten() {
            let _ = writeln!(
                out,
                "  {}  {}{}",
                printable(m["name"].as_str().unwrap_or_default()),
                m["health"].as_str().unwrap_or_default(),
                last_known_words(m)
            );
            for s in m["sessions"].as_array().into_iter().flatten() {
                print_session(out, s, 2);
            }
        }
    }
    if tree.is_empty() {
        let _ = match &only {
            Some(p) => writeln!(out, "no agents on {} on any of your machines", printable(p)),
            None => writeln!(
                out,
                "no agents on any of your machines yet — sessions show here once the gruntas plugin registers them"
            ),
        };
    }
    for (_, name, e) in &unopened {
        let _ = writeln!(
            out,
            "{}'s status board does not open here: {}",
            printable(name),
            printable(e)
        );
    }
    for line in &said {
        let _ = writeln!(out, "{line}");
    }
    if let Some((line, _)) = assistant {
        let _ = writeln!(out, "{line}");
    }
    Ok(())
}

/// `machines`' sessions as `gruntas status --json` gives them: by project,
/// `only` that one when given, then machine, then parent session; and how
/// many sessions that is. "Quiet for" is as of `now`.
pub(crate) fn tree(
    machines: &[Machine],
    only: Option<&str>,
    now: jiff::Timestamp,
) -> (Vec<Value>, usize) {
    // Project → machine (by its place in `machines`) → its Tasks.
    let mut projects: BTreeMap<String, BTreeMap<usize, Vec<&Task>>> = BTreeMap::new();
    for (i, m) in machines.iter().enumerate() {
        for t in &m.board.tasks {
            let p = project_of(t);
            if only.is_none_or(|o| o == p) {
                projects.entry(p).or_default().entry(i).or_default().push(t);
            }
        }
    }
    let session = |m: &Machine, t: &Task| {
        let g = &t.metadata.gruntas;
        json!({
            "id": t.id,
            "state": t.status.state,
            "health": g.health.as_ref().map_or(Health::Unknown, |h| h.value),
            "quietForSeconds": quiet(m, t, now).map(|q| q.as_secs()),
            "summary": t.status.message.as_ref().map(|s| s.summary()),
            "lastActivity": g.last_activity.as_ref().map(|l| &l.value),
            "harness": g.harness.as_ref().map(|h| &h.value),
        })
    };
    let tree: Vec<Value> = projects
        .iter()
        .map(|(p, by_machine)| {
            let ms: Vec<Value> = by_machine
                .iter()
                .map(|(&i, tasks)| {
                    let m = &machines[i];
                    // A session continued on the other harness is one chain,
                    // shown as its newest session's row.
                    let shown: Vec<&Task> = tasks.iter().copied().filter(|t| !tasks.iter().any(|o| o.id != t.id && continued_from(o) == Some(t.id.as_str()))).collect();
                    let row = |t: &Task| {
                        let mut v = session(m, t);
                        v["continuedFrom"] = json!(chain(t, tasks));
                        v
                    };
                    let sessions: Vec<Value> = roots(&shown).into_iter().map(|t| with_children(t, &shown, &row)).collect();
                    json!({"device": m.device, "name": m.name, "health": m.health, "publishedAt": m.board.published_at, "live": m.live.is_some(), "lastKnownSeconds": last_known(m, now).map(|d| d.as_secs()), "needsUpdate": m.needs_update, "sessions": sessions})
                })
                .collect();
            json!({"project": p, "machines": ms})
        })
        .collect();
    let n: usize = projects
        .values()
        .flat_map(|m| m.values())
        .map(Vec::len)
        .sum();
    (tree, n)
}

/// How long `t` has been quiet as of `now`: from its board's publish time
/// and when the board was received, or from its own record's (central
/// state D3), never across two clocks.
fn quiet(m: &Machine, t: &Task, now: jiff::Timestamp) -> Option<jiff::SignedDuration> {
    match m.live.as_ref().and_then(|l| l.sessions.get(&t.id)) {
        Some((published_at, received)) => {
            let own = Board {
                device: m.device.clone(),
                published_at: published_at.clone(),
                sessions: Vec::new(),
                tasks: Vec::new(),
                load_history: Vec::new(),
            };
            status::quiet_for(&own, t, *received, now)
        }
        None => status::quiet_for(&m.board, t, m.received_at, now),
    }
}

/// The Tasks with no parent among `tasks`, in the board's order; then, so
/// that parents naming each other in a cycle still show, the first of
/// each such group no root reaches.
fn roots<'a>(tasks: &[&'a Task]) -> Vec<&'a Task> {
    let mut roots: Vec<&Task> = tasks
        .iter()
        .copied()
        .filter(|t| parent(t).is_none_or(|p| p == t.id || !tasks.iter().any(|o| o.id == p)))
        .collect();
    let mut reached: Vec<&str> = Vec::new();
    let reach = |from: &'a Task, reached: &mut Vec<&'a str>| {
        let mut todo = vec![from];
        while let Some(t) = todo.pop() {
            if !reached.contains(&t.id.as_str()) {
                reached.push(&t.id);
                todo.extend(
                    tasks
                        .iter()
                        .copied()
                        .filter(|c| parent(c) == Some(t.id.as_str())),
                );
            }
        }
    };
    for r in &roots {
        reach(r, &mut reached);
    }
    for t in tasks {
        if !reached.contains(&t.id.as_str()) {
            roots.push(t);
            reach(t, &mut reached);
        }
    }
    roots
}

fn continued_from(t: &Task) -> Option<&str> {
    t.metadata
        .gruntas
        .continued_from
        .as_ref()
        .map(|c| c.value.as_str())
}

/// The sessions `t` continues, oldest first, as far as `tasks` go back.
fn chain<'a>(t: &'a Task, tasks: &[&'a Task]) -> Vec<&'a str> {
    let mut back = Vec::new();
    let mut at = t;
    while let Some(from) = continued_from(at).filter(|f| *f != t.id && !back.contains(f)) {
        back.push(from);
        match tasks.iter().find(|o| o.id == from) {
            Some(o) => at = o,
            None => break,
        }
    }
    back.reverse();
    back
}

fn parent(t: &Task) -> Option<&str> {
    t.metadata
        .gruntas
        .parent_session_id
        .as_ref()
        .map(|p| p.value.as_str())
}

/// `t` as `row` makes it, with its children under `children`, depth first.
/// A cycle among parents is cut where it closes.
fn with_children(t: &Task, tasks: &[&Task], row: &dyn Fn(&Task) -> Value) -> Value {
    fn walk(
        t: &Task,
        tasks: &[&Task],
        row: &dyn Fn(&Task) -> Value,
        seen: &mut Vec<String>,
    ) -> Value {
        seen.push(t.id.clone());
        let mut v = row(t);
        let mut children = Vec::new();
        for c in tasks {
            if parent(c) == Some(t.id.as_str()) && !seen.contains(&c.id) {
                children.push(walk(c, tasks, row, seen));
            }
        }
        v["children"] = Value::Array(children);
        v
    }
    walk(t, tasks, row, &mut Vec::new())
}

fn print_session(out: &mut dyn std::io::Write, s: &Value, depth: usize) {
    let state = serde_json::from_value::<TaskState>(s["state"].clone())
        .map_or_else(|_| "unspecified".into(), state_word);
    let quiet = s["quietForSeconds"].as_i64().map_or_else(
        || "quiet ?".to_string(),
        |q| format!("quiet {}", span(jiff::SignedDuration::from_secs(q))),
    );
    let summary = s["summary"]
        .as_str()
        .map(|m| format!("  {}", printable(m)))
        .unwrap_or_default();
    let ids: Vec<&str> = s["continuedFrom"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&s["id"]])
        .filter_map(Value::as_str)
        .collect();
    let _ = writeln!(
        out,
        "{:indent$}{}  {state}  {}  {quiet}{summary}",
        "",
        printable(&ids.join(" → ")),
        s["health"].as_str().unwrap_or_default(),
        indent = depth * 2
    );
    for c in s["children"].as_array().into_iter().flatten() {
        print_session(out, c, depth + 1);
    }
}

/// The machine whose board lists the session `target`, its id in full or 8
/// or more characters it starts with: the machine, the session's full id
/// and its device. `none` says what was looked for when nothing is found.
fn holder<'a>(
    machines: &'a [Machine],
    target: &str,
    none: &str,
) -> Result<(&'a Machine, &'a String, gruntas_client::e2e::DeviceId), Error> {
    let on = |exact: bool| -> Vec<(&Machine, &String)> {
        machines
            .iter()
            .flat_map(|m| {
                m.board
                    .sessions
                    .iter()
                    .filter(move |s| {
                        if exact {
                            *s == target
                        } else {
                            target.len() >= 8 && s.starts_with(target)
                        }
                    })
                    .map(move |s| (m, s))
            })
            .collect()
    };
    let mut found = on(true);
    if found.is_empty() {
        found = on(false);
    }
    // One session on two boards (moved, its old machine's board not yet
    // replaced): the machine that is up, then the newest board.
    let first = found.first().map(|(_, s)| s.as_str());
    if found.iter().all(|(_, s)| Some(s.as_str()) == first) {
        found.sort_by_key(|(m, _)| {
            (
                m.health == Health::Serving,
                m.board.published_at.parse::<jiff::Timestamp>().ok(),
            )
        });
        found.drain(..found.len().saturating_sub(1));
    }
    let (m, s) = match found[..] {
        [one] => one,
        [] => {
            return Err(fail(
                "no_agent",
                format!(
                    "{none} '{}' — gruntas machines and gruntas status list them",
                    printable(target)
                ),
            ));
        }
        _ => {
            return Err(fail(
                "ambiguous_session",
                format!(
                    "'{}' names more than one session — give more of its id",
                    printable(target)
                ),
            ));
        }
    };
    let d = gruntas_client::e2e::DeviceId::parse(&m.device)
        .ok_or_else(|| fail("bad_board", "a board names no device id"))?;
    Ok((m, s, d))
}

/// The god agent's question `command` (made with the session's full id) of
/// the machine whose board lists `session`, through `god::ask`: the
/// machine's name and its answer (gruntas-mcp's gruntas_read). A machine
/// whose presence lapsed is said at once, with nothing sent.
pub fn ask_holder(
    session: &str,
    command: impl FnOnce(String) -> HostCommand,
) -> Result<(String, HostAnswer), Error> {
    use gruntas_harness::sync::god;
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let k = keys(ctx)?;
        let (_, (machines, _, _)) = read(ctx, &k, "the god agent")?;
        let (m, s, device) = holder(&machines, session, "no session")?;
        if m.health != Health::Serving {
            return Err(fail(
                "machine_unknown",
                format!(
                    "{} is UNKNOWN: its presence lapsed, so it was not asked — start the server there: gruntas server install",
                    m.name
                ),
            ));
        }
        let a = super::synced::announcer(ctx, false)?;
        let answer = god::ask(&a, &device, &m.name, &command(s.clone()), god::ASK_WAIT)
            .map_err(|(code, why)| fail(&code, why))?;
        Ok((m.name.clone(), answer))
    })
}

/// `gruntas ping <machine|session>`.
pub(super) fn ping(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [target] = args else {
        return Err(fail(
            "bad_args",
            "`gruntas ping` takes one machine or session, e.g. gruntas ping laptop — gruntas machines and gruntas status list them",
        ));
    };
    let k = keys(ctx)?;
    // A machine by its name or id, else a session on the boards.
    let (api, device, session) = match find_device(&k.chain, target) {
        Ok(Some(d)) => (signed(ctx, &k, "gruntas ping")?, d.id(), None),
        Ok(None) => {
            let (api, (machines, _, _)) = read(ctx, &k, "gruntas ping")?;
            let (_, s, d) = holder(&machines, target, "no machine or session")?;
            (api, d, Some(s.clone()))
        }
        Err(e) => return Err(e),
    };
    let name = name_of(&k, &device.to_string());
    // D4: a machine whose presence lapsed is UNKNOWN, said without waiting.
    let presences = match api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(e) => return Err(e),
    };
    let presence = presences
        .iter()
        .find(|p| p.device.eq_ignore_ascii_case(&device.to_string()));
    if !presence.is_some_and(|p| p.online) {
        let seen = presence.map_or_else(
            || "not announced now".to_string(),
            |p| {
                format!(
                    "last seen {}",
                    super::synced::ago(&p.updated_at, jiff::Timestamp::now())
                )
            },
        );
        let mut e = fail(
            "machine_unknown",
            format!(
                "{name} is UNKNOWN: its presence lapsed ({seen}), so it was not pinged — start the server there: gruntas server install"
            ),
        );
        let mut details =
            json!({"machine": name, "device": device.to_string(), "health": Health::Unknown});
        if let Some(s) = &session {
            details["session"] = json!(s);
        }
        e.body.insert("details".into(), details);
        return Err(e);
    }
    let id = command_id();
    let sealed = host_command::seal_command(
        &HostCommand::Ping {
            session: session.clone(),
        },
        &id,
        &k.device,
        &device,
        &k.user,
        k.chain.generation(),
    )
    .map_err(|e| fail("seal_failed", e))?;
    let started = std::time::Instant::now();
    api.send_host_command(&device.to_string(), &id, &sealed)?;
    if ctx.format == Format::Human {
        let _ = writeln!(
            ctx.io.stderr,
            "gruntas: pinged {name} — it answers at its next presence refresh, within about 10 s (waiting up to {} s)…",
            ANSWER_WAIT.as_secs()
        );
    }
    let deadline = started + ANSWER_WAIT;
    let answer = loop {
        match api.host_command(&device.to_string(), &id) {
            Ok(s) if s.answered => {
                let Some(sealed) = s.answer else {
                    return Err(fail(
                        "bad_answer",
                        format!("{name} answered with nothing this gruntas reads"),
                    ));
                };
                break host_command::open_answer(
                    &sealed, &id, &device, &k.device, &k.user, &k.chain,
                )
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
                    "{name} didn't answer within {} s, though its presence is live",
                    ANSWER_WAIT.as_secs()
                ),
            ));
        }
        std::thread::sleep(ANSWER_EVERY);
    };
    let took = started.elapsed().as_secs_f64();
    let pong = match answer {
        HostAnswer::Pong { session: s, .. } => s,
        // An older gruntas there knows no ping.
        HostAnswer::Refused { code, message } => {
            return Err(fail(
                if code == "unknown_command" {
                    "host_outdated"
                } else {
                    "host_refused"
                },
                printable(&message),
            ));
        }
        _ => {
            return Err(fail(
                "bad_answer",
                format!("{name} answered the ping as something else"),
            ));
        }
    };
    let quiet = pong.as_ref().and_then(SessionPing::quiet_for);
    let session_json = session.as_ref().map(|s| {
        let p = pong.as_ref();
        json!({"id": s, "health": p.map_or(Health::Unknown, |p| p.health), "lastActivity": p.and_then(|p| p.last_activity.as_ref()), "quietForSeconds": quiet.map(|q| q.as_secs())})
    });
    if ctx.format != Format::Human {
        let data = json!({"machine": name, "device": device.to_string(), "health": Health::Serving, "answeredInSeconds": (took * 10.0).round() / 10.0, "session": session_json});
        return super::sessions::emit_data(ctx, data, format!("{name} answered in {took:.1} s"));
    }
    let out = &mut *ctx.io.stdout;
    match (&session, &pong) {
        (Some(s), Some(p)) => {
            let last = quiet.map_or_else(
                || "no activity known".to_string(),
                |q| format!("last activity {} ago", span(q)),
            );
            let _ = writeln!(
                out,
                "{} on {name}: answered in {took:.1} s  {}  {last}",
                printable(s),
                health_word(p.health)
            );
        }
        (Some(s), None) => {
            let _ = writeln!(
                out,
                "{} on {name}: answered in {took:.1} s  UNKNOWN  its host says nothing of it",
                printable(s)
            );
        }
        (None, _) => {
            let _ = writeln!(out, "{name}: answered in {took:.1} s");
        }
    }
    Ok(())
}

/// `gruntas lists [project] [list] [page]` (lists-and-decisions R-DEC-8): what
/// gruntas-mcp's gruntas_lists reads, on a terminal.
pub(super) fn lists(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    // `-` for none: `gruntas lists - - <page>` reads on through every list.
    let given = |s: &String| (s != "-").then(|| s.clone());
    let a = match args {
        [] => json!({}),
        [p] => json!({ "project": given(p) }),
        [p, l] => json!({ "project": given(p), "list": given(l) }),
        [p, l, page] => json!({ "project": given(p), "list": given(l), "page": page }),
        _ => {
            return Err(fail(
                "bad_args",
                "`gruntas lists` takes at most a project, a list's key and a page, e.g. gruntas lists github.com/acme/app integration/x",
            ));
        }
    };
    let (text, data) = crate::mcp::lists::read(ctx.io.env, &a, false)?;
    if ctx.format != Format::Human {
        return super::sessions::emit_data(ctx, data, "lists".into());
    }
    let _ = writeln!(ctx.io.stdout, "{text}");
    Ok(())
}

/// gruntas-mcp's gruntas_status (GA03): every machine's board, read and
/// opened as `gruntas status` reads them, and the devices whose board did
/// not open.
pub(crate) fn boards() -> Result<Seen, Error> {
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let k = keys(ctx)?;
        read(ctx, &k, "the god agent").map(|(_, seen)| seen)
    })
}

/// A machine asked by the god agent: its name, its device and its answer.
pub(crate) type Asked = (String, String, Result<HostAnswer, (String, String)>);

/// gruntas-mcp's gruntas_changes (GA03): `command`, made for each machine
/// with a board by its device id, asked of them all at once through
/// `god::ask`. A machine whose presence lapsed, or whose board does not
/// open here, is answered `machine_unknown` at once, with nothing sent.
pub(crate) fn ask_every(command: impl Fn(&str) -> HostCommand + Sync) -> Result<Vec<Asked>, Error> {
    ask_some(|_, _| true, command).map(|(_, asked)| asked)
}

/// `ask_every`, of the machines `want` takes by device id and whether it
/// is this machine (gruntas-mcp's gruntas_lists reads this one itself):
/// this machine's device id, and the answers.
pub(crate) fn ask_some(
    want: impl Fn(&str, bool) -> bool,
    command: impl Fn(&str) -> HostCommand + Sync,
) -> Result<(String, Vec<Asked>), Error> {
    ask_where(want, |_| None, command).map(|(me, asked, _)| (me, asked))
}

/// gruntas-mcp's gruntas_changes (central state D21, R-CST-17): each
/// machine whose change log is in the store answered from it after
/// `since` its device, with nothing sent; every other asked, as
/// `ask_every`. With the answers, "last known <age> ago" by device for
/// each machine read from the store whose head is not fresh.
pub(crate) fn changes_every(
    since: impl Fn(&str) -> String + Sync,
) -> Result<(Vec<Asked>, BTreeMap<String, String>), Error> {
    let now = jiff::Timestamp::now();
    let mut known = BTreeMap::new();
    let (_, asked, machines) = ask_where(
        |_, _| true,
        |m| {
            Some(match m.changes.clone()? {
                Ok(log) => Ok(HostAnswer::Changes(
                    gruntas_harness::sync::god::changes::after(log, &since(&m.device)),
                )),
                Err(why) => Err(("machine_unknown".to_string(), format!("{}: {why}", m.name))),
            })
        },
        |device| HostCommand::Changes {
            since: since(device),
        },
    )?;
    for m in machines.iter().filter(|m| m.changes.is_some()) {
        if let Some(age) = last_known(m, now) {
            known.insert(m.device.clone(), format!("last known {} ago", span(age)));
        }
    }
    Ok((asked, known))
}

/// `ask_some`, each machine `here` answers for left unasked; with the
/// machines read.
fn ask_where(
    want: impl Fn(&str, bool) -> bool,
    here: impl Fn(&Machine) -> Option<Result<HostAnswer, (String, String)>> + Sync,
    command: impl Fn(&str) -> HostCommand + Sync,
) -> Result<(String, Vec<Asked>, Vec<Machine>), Error> {
    use gruntas_harness::sync::god;
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| {
        let k = keys(ctx)?;
        let (_, (mut machines, mut unopened, _)) = read(ctx, &k, "the god agent")?;
        let me = k.device.to_string();
        machines.retain(|m| want(&m.device, m.device.eq_ignore_ascii_case(&me)));
        unopened.retain(|(d, _, _)| want(d, d.eq_ignore_ascii_case(&me)));
        let a = super::synced::announcer(ctx, false)?;
        let unknown = |why: String| Err(("machine_unknown".to_string(), why));
        let mut asked: Vec<Asked> = std::thread::scope(|s| {
            let threads: Vec<_> = machines
                .iter()
                .map(|m| {
                    let (a, command, here) = (&a, &command, &here);
                    s.spawn(move || {
                        let answer = match gruntas_client::e2e::DeviceId::parse(&m.device) {
                            _ if let Some(answer) = here(m) => answer,
                            _ if m.health != Health::Serving => unknown(format!(
                                "{} is UNKNOWN: its presence lapsed, so it was not asked",
                                m.name
                            )),
                            None => unknown(format!("{}'s board names no device id", m.name)),
                            Some(d) => god::ask(a, &d, &m.name, &command(&m.device), god::ASK_WAIT),
                        };
                        (m.name.clone(), m.device.clone(), answer)
                    })
                })
                .collect();
            threads
                .into_iter()
                .zip(&machines)
                .map(|(t, m)| {
                    t.join().unwrap_or_else(|_| {
                        (
                            m.name.clone(),
                            m.device.clone(),
                            Err((
                                "machine_unknown".into(),
                                format!("asking {} failed here", m.name),
                            )),
                        )
                    })
                })
                .collect()
        });
        asked.extend(unopened.into_iter().map(|(d, n, e)| {
            (
                n.clone(),
                d,
                unknown(format!("{n}'s status board does not open here: {e}")),
            )
        }));
        Ok((me, asked, machines))
    })
}

/// gruntas-mcp's gruntas_ping (GA03): `gruntas ping <target> --json`'s data,
/// run in this process.
pub(crate) fn ping_data(target: &str) -> Result<Value, Error> {
    let (mut out, mut err) = (Vec::new(), std::io::sink());
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    {
        let mut io = super::Io {
            stdout: &mut out,
            stderr: &mut err,
            env: &env,
            tty: false,
            err_tty: false,
            stdin_tty: false,
        };
        let mut f = super::flags::Flags::default();
        f.quiet = true;
        let mut ctx = Ctx {
            io: &mut io,
            f,
            format: Format::Json,
            colour: false,
            filter: None,
        };
        ping(&mut ctx, &[target.to_string()])?;
    }
    serde_json::from_slice(&out).map_err(|e| {
        fail(
            "bad_answer",
            format!("gruntas ping did not print JSON: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::status::{Field, Message, TaskMetadata, TaskStatus};

    fn task(id: &str, state: TaskState, harness: &str, from: Option<&str>, summary: &str) -> Task {
        let mut t = Task {
            id: id.into(),
            status: TaskStatus {
                state,
                message: Some(Message::text("m", summary)),
                timestamp: "2026-11-24T12:00:00Z".into(),
            },
            history: Vec::new(),
            metadata: TaskMetadata::default(),
        };
        let g = &mut t.metadata.gruntas;
        g.project = Some(Field::harness("github.com/acme/app".into()));
        g.harness = Some(Field::harness(harness.into()));
        g.health = Some(Field::harness(if state.is_terminal() {
            Health::NotServing
        } else {
            Health::Serving
        }));
        g.continued_from = from.map(|f| Field::harness(f.into()));
        g.last_activity = Some(Field::harness("2026-11-24T12:00:00Z".into()));
        t
    }

    /// RL04 (D6): a session continued on the other harness, twice, is one
    /// chain in `gruntas status`: its newest session's row, naming the
    /// ones it continues, oldest first.
    #[test]
    fn rl04_status_shows_a_continued_session_as_one_chain() {
        let tasks = vec![
            task("a", TaskState::Canceled, "claude", None, "continued on b"),
            task(
                "b",
                TaskState::Canceled,
                "codex",
                Some("a"),
                "continued on c",
            ),
            task(
                "c",
                TaskState::Working,
                "claude",
                Some("b"),
                "wiring the handoff",
            ),
            task("x", TaskState::Working, "claude", None, "something else"),
        ];
        let board = Board {
            device: "aa".into(),
            published_at: "2026-11-24T12:00:00Z".into(),
            sessions: tasks.iter().map(|t| t.id.clone()).collect(),
            tasks,
            load_history: Vec::new(),
        };
        let now: jiff::Timestamp = "2026-11-24T12:00:00Z".parse().unwrap();
        let machines = [Machine {
            device: "aa".into(),
            name: "laptop".into(),
            health: Health::Serving,
            board,
            received_at: now,
            live: None,
            needs_update: false,
            reports: Vec::new(),
            changes: None,
        }];
        let (tree, _) = tree(&machines, None, now);
        let sessions = tree[0]["machines"][0]["sessions"].as_array().unwrap();
        let rows: Vec<(&str, &Value)> = sessions
            .iter()
            .map(|s| (s["id"].as_str().unwrap(), &s["continuedFrom"]))
            .collect();
        assert_eq!(rows, [("c", &json!(["a", "b"])), ("x", &json!([]))]);
        let mut out = Vec::new();
        print_session(&mut out, &sessions[0], 2);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "    a → b → c  working  SERVING  quiet 0s  wiring the handoff\n"
        );
    }
}
