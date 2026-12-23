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
/// The project a session outside any git repository is listed under
/// (projects D3).
const NO_PROJECT: &str = gruntas_client::project::NOT_A_REPO;

/// One machine's board as read: the machine's name on the device list, its
/// health, and the board with when it was received.
pub(crate) struct Machine {
    pub(crate) device: String,
    /// Its shown name (the machine names spec, R-NAME-4): the one the
    /// person chose, else its Tailscale default, else its chain name.
    pub(crate) name: String,
    /// The handle it is typed as; none when nothing of its name makes one.
    pub(crate) handle: Option<String>,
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
/// what was said of the read as a whole, and a line for each other machine
/// on the list that isn't seen (Onboarding A's D15, `silent`).
pub(crate) type Seen = (Vec<Machine>, Vec<Unopened>, Vec<String>, Vec<String>);

/// Every machine's sessions, read from the central store where it
/// publishes there and through its board where not (`status_store::read`,
/// its cache in gruntas's home); the devices whose board did not open; and
/// what was said of the read as a whole.
fn read(ctx: &Ctx, k: &Keys, what: &str) -> Result<(Client, Seen), Error> {
    read_with(ctx, k, signed(ctx, k, what)?)
}

/// `read` through `api`.
fn read_with(ctx: &Ctx, k: &Keys, api: Client) -> Result<(Client, Seen), Error> {
    read_ledger(ctx, k, api).map(|(api, seen, _)| (api, seen))
}

/// `read_with`, and every machine's ledger records as each last reported
/// them (projects D21): what `gruntas projects` reads.
pub(crate) fn read_ledger(
    ctx: &Ctx,
    k: &Keys,
    api: Client,
) -> Result<(Client, Seen, Vec<gruntas_harness::sync::ledger::Reported>), Error> {
    let mut machines = Vec::new();
    let mut unopened = Vec::new();
    let cache = super::chain::home(ctx)
        .ok()
        .map(|h| h.join(status_store::CACHE_FILE));
    let mut reading = status_store::read(&status_store::Reader {
        api: &api,
        keys: &k.user,
        chain: &k.chain,
        cache: cache.as_deref(),
    })?;
    let named = super::synced::named(ctx, k, &api);
    for r in std::mem::take(&mut reading.machines) {
        let (name, handle) = named.view(&r.device).map_or_else(
            || (name_of(k, &r.device), None),
            |v| (printable(&v.name), v.handle.clone()),
        );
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
                    handle,
                    board,
                    received_at: r.received_at,
                    live: r.live,
                    needs_update: r.needs_update,
                    reports: r.reports,
                    changes,
                });
            }
            Err(e) => unopened.push((r.device, labelled(&name, handle.as_deref()), e)),
        }
    }
    machines.sort_by(|a, b| a.name.cmp(&b.name).then(a.device.cmp(&b.device)));
    let silent = silent(k, &named, &machines, &unopened, &reading);
    Ok((
        api,
        (machines, unopened, reading.notes, silent),
        reading.ledger,
    ))
}

/// D15's line for each other machine on the list (browsers, phones and the
/// recovery kit are no machines) that isn't seen: no live board or head of
/// its in the store, no live presence, and not announced asleep (`gruntas
/// machines` says that one). None when the read did not speak for every
/// machine (its notes say why), so an unreachable registry never reads as
/// every machine stopped.
fn silent(
    k: &Keys,
    named: &gruntas_harness::sync::machine_names::Named,
    machines: &[Machine],
    unopened: &[Unopened],
    reading: &status_store::Reading,
) -> Vec<String> {
    use gruntas_client::device_chain::Kind;
    if !reading.notes.is_empty() {
        return Vec::new();
    }
    let seen = |id: &str| {
        machines
            .iter()
            .any(|m| m.device.eq_ignore_ascii_case(id) && m.health == Health::Serving)
            || unopened.iter().any(|(d, ..)| d.eq_ignore_ascii_case(id))
            || reading.present.iter().any(|d| d.eq_ignore_ascii_case(id))
    };
    k.chain
        .devices()
        .iter()
        .filter(|d| d.kind == Kind::Device && d.id() != k.device)
        .map(|d| d.id().to_string())
        .filter(|id| !seen(id))
        .map(|id| match named.view(&id) {
            Some(v) => super::synced::silent_line(
                &gruntas_harness::sync::machine_names::label(&v),
                &v.name,
            ),
            None => super::synced::silent_line(&name_of(k, &id), &name_of(k, &id)),
        })
        .map(|l| printable(&l))
        .collect()
}

impl Machine {
    /// Its shown name with its handle beside it (R-NAME-4).
    pub(crate) fn shown(&self) -> String {
        labelled(&self.name, self.handle.as_deref())
    }
}

/// `name (handle)`, as `machine_names::label` says a machine; the name
/// alone when it is its own handle, or has none.
pub(crate) fn labelled(name: &str, handle: Option<&str>) -> String {
    match handle {
        Some(h) if h != name => format!("{name} ({h})"),
        _ => name.to_string(),
    }
}

/// What a person reads beside the tree: each machine still read through
/// its board that needs updating, what each machine's head caught, and
/// the notes on the read.
pub(crate) fn said(machines: &[Machine], notes: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = machines
        .iter()
        .filter(|m| m.needs_update)
        .map(|m| format!("{} needs updating to show here live", printable(&m.shown())))
        .collect();
    lines.extend(machines.iter().flat_map(|m| {
        m.reports
            .iter()
            .map(move |r| format!("{}: {}", printable(&m.shown()), printable(r)))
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
pub(crate) fn name_of(k: &Keys, device: &str) -> String {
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

/// What the board read: the board itself, and what `gruntas status` says
/// beside it (W1 D4).
pub(crate) struct BoardRead {
    pub(crate) view: gruntas_client::board::View,
    /// Every session read, before a project narrows the view.
    pub(crate) sessions: Vec<gruntas_client::board::Session>,
    pub(crate) now: jiff::Timestamp,
    /// This machine's shown name: its host name before sign-in.
    pub(crate) this_name: String,
    /// Signed in, with sync keys: other machines are read from the store.
    pub(crate) signed_in: bool,
    /// The machines read from the store.
    pub(crate) machines: Vec<Machine>,
    pub(crate) unopened: Vec<Unopened>,
    pub(crate) notes: Vec<String>,
    /// What to tell the person about the read: this machine's daemon not
    /// running, the store not answering.
    pub(crate) attention: Vec<String>,
    /// D15: signed in, its daemon answering, and the person's other
    /// machines don't see this one: why (`health::not_visible`).
    pub(crate) not_visible: Option<String>,
}

/// The board as of now (W1 D4): this machine's sessions from its daemon,
/// with no keys and no request to the registry; those running here that
/// never registered (D5); and, once signed in, other machines' from the
/// store, merged with the daemon winning. Only the projects `only` names
/// (every origin of one), when given. A registry that does not answer, or
/// takes longer than `deadline`, leaves this machine's board standing,
/// with a line saying so.
pub(crate) fn read_board(
    ctx: &Ctx,
    only: Option<&[String]>,
    deadline: Option<std::time::Duration>,
) -> Result<BoardRead, Error> {
    use gruntas_client::board::{Scope, Session, merge, sort};
    use gruntas_harness::board::LocalRead;
    let now = jiff::Timestamp::now();
    // Signed in: an account to ask the store with, and this machine's sync
    // keys to open it. Keys left after `gruntas logout` are not signed in.
    let k = match keys(ctx) {
        Ok(k) if super::agent::new_client(ctx).is_ok_and(|c| c.authenticated()) => Some(k),
        Ok(_) => None,
        Err(e) if e.code() == "not_set_up" => None,
        Err(e) => return Err(e),
    };
    let mut attention = Vec::new();
    let (machines, unopened, notes, silent) = match &k {
        None => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        Some(k) => match signed(ctx, k, "gruntas status")
            .map(|api| match deadline {
                Some(d) => api.deadline(d),
                None => api,
            })
            .and_then(|api| read_with(ctx, k, api))
        {
            Ok((_, seen)) => seen,
            Err(e) => {
                attention.push(format!(
                    "your other machines can't be read now: {}",
                    printable(
                        e.body
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or(&e.code())
                    )
                ));
                (Vec::new(), Vec::new(), Vec::new(), Vec::new())
            }
        },
    };
    let this_device = k.as_ref().map(|k| k.device.to_string());
    let this_name = this_device
        .as_deref()
        .and_then(|d| machines.iter().find(|m| m.device.eq_ignore_ascii_case(d)))
        .map_or_else(|| super::machine::name(ctx), |m| m.name.clone());
    let local = match gruntas_harness::daemon::socket(ctx.io.env) {
        Ok(socket) => gruntas_harness::board::DaemonRead {
            socket,
            machine_name: this_name.clone(),
        }
        .read(now),
        Err(e) => gruntas_harness::board::Local {
            machine_name: this_name.clone(),
            sessions: Vec::new(),
            attention: vec![printable(&e)],
        },
    };
    // Its daemon answers (`NOT_SERVING` says when not).
    let answers = !local
        .attention
        .iter()
        .any(|a| a == gruntas_harness::board::NOT_SERVING);
    attention.extend(local.attention);
    // D15: the person's other machines that joined and aren't seen.
    attention.extend(silent);
    // D15: signed in, and the person's other machines don't see this one.
    let not_visible = if k.is_some() && answers {
        super::health::not_visible(ctx, now.as_millisecond())
    } else {
        None
    };
    let registered: Vec<String> = local
        .sessions
        .iter()
        .map(|s| s.id.clone())
        .chain(
            machines
                .iter()
                .flat_map(|m| m.board.sessions.iter().cloned()),
        )
        .collect();
    let discovered = discovery(ctx, &this_name).discover(&registered, now);
    // A machine whose presence lapsed is "last known", and nothing of it
    // reads as alive (D7).
    let remote: Vec<Session> = machines
        .iter()
        .flat_map(|m| {
            // Its head's age when it has one; else its board's.
            let published = m
                .board
                .published_at
                .parse::<jiff::Timestamp>()
                .ok()
                .map(|at| now.duration_since(at).max(jiff::SignedDuration::ZERO));
            let age = last_known(m, now);
            let lapsed = age.is_some() || m.health != Health::Serving;
            let age = age.or(published).filter(|_| lapsed);
            m.board.tasks.iter().map(move |t| {
                let mut s = Session::of_task(t, &m.device, &m.name, quiet(m, t, now), now);
                s.live &= !lapsed;
                s.machine_lapsed = lapsed;
                s.machine_last_known = age;
                s
            })
        })
        .collect();
    let sessions = merge(
        local.sessions,
        discovered,
        remote,
        this_device.as_deref(),
        &this_name,
    );
    let mut b = BoardRead {
        view: sort(
            &[],
            Scope {
                project: None,
                this_machine_only: k.is_none(),
            },
            now,
        ),
        sessions,
        now,
        this_name,
        signed_in: k.is_some(),
        machines,
        unopened,
        notes,
        attention,
        not_visible,
    };
    b.only(only);
    Ok(b)
}

impl BoardRead {
    /// The board of the projects `only` names (every origin of one), or of
    /// every project.
    pub(crate) fn only(&mut self, only: Option<&[String]>) {
        let mine = |s: &&gruntas_client::board::Session| {
            only.is_none_or(|o| {
                o.contains(&s.project.clone().unwrap_or_else(|| NO_PROJECT.to_string()))
            })
        };
        let shown: Vec<gruntas_client::board::Session> =
            self.sessions.iter().filter(mine).cloned().collect();
        self.view = gruntas_client::board::sort(&shown, self.view.scope.clone(), self.now);
    }

    /// The project keys its sessions are filed under: what a project
    /// argument is named among (D10).
    pub(crate) fn projects(&self) -> Vec<String> {
        let mut v = projects_of(&self.machines);
        v.extend(self.sessions.iter().filter_map(|s| s.project.clone()));
        v.sort();
        v.dedup();
        v
    }
}

/// The sessions running here that never registered (W1 D5): this user's
/// `claude` and `codex` processes, matched to the transcripts under every
/// Claude Code and Codex config home gruntas knows. A debug build takes its
/// process table from `GRUNTAS_TEST_PROCESSES` (a JSON list of `{pid,
/// name, cwd, startedSecondsAgo}`) when set: the seeded fixture's liveness
/// seam (R-BRD-10).
fn discovery(ctx: &Ctx, machine_name: &str) -> Box<dyn gruntas_harness::board::Discovery> {
    use super::plugin_state::Agent;
    use gruntas_harness::discovery::{Claude, Codex, Matcher, Source, System};
    // Every home gruntas knows, and each harness's default one where it is
    // a directory, on the PATH or not: an IDE starts one by its full path.
    let mut homes = super::plugin_state::homes(ctx);
    let user = ctx.env("HOME");
    for agent in [Agent::Claude, Agent::Codex] {
        let set = ctx.env(agent.var());
        let default = match (set.is_empty(), user.is_empty()) {
            (false, _) => std::path::PathBuf::from(set),
            (true, false) => std::path::Path::new(&user).join(agent.default_dir()),
            (true, true) => continue,
        };
        let default = gruntas_api::home::lexical(&default);
        if default.is_dir() && !homes.iter().any(|(a, h, _)| *a == agent && *h == default) {
            homes.push((agent, default, Vec::new()));
        }
    }
    let of = |a: Agent| {
        homes
            .iter()
            .filter(|(x, ..)| *x == a)
            .map(|(_, h, _)| h.clone())
            .collect::<Vec<_>>()
    };
    let processes: Box<dyn gruntas_harness::board::Processes> = match test_processes(ctx) {
        Some(p) => Box::new(gruntas_harness::board::FixedProcesses(p)),
        None => Box::new(System),
    };
    Box::new(Matcher {
        processes,
        sources: vec![
            Source {
                reader: Box::new(Claude),
                homes: of(Agent::Claude),
            },
            Source {
                reader: Box::new(Codex),
                homes: of(Agent::Codex),
            },
        ],
        machine_name: machine_name.to_string(),
    })
}

/// The process table `GRUNTAS_TEST_PROCESSES` names, in a debug build only.
fn test_processes(ctx: &Ctx) -> Option<Vec<gruntas_harness::board::Process>> {
    let path = ctx.env("GRUNTAS_TEST_PROCESSES");
    if !cfg!(debug_assertions) || path.is_empty() {
        return None;
    }
    let listed: Vec<Value> = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let now = jiff::Timestamp::now();
    Some(
        listed
            .iter()
            .filter_map(|p| {
                let ago =
                    jiff::SignedDuration::from_secs(p["startedSecondsAgo"].as_i64().unwrap_or(0));
                Some(gruntas_harness::board::Process {
                    pid: u32::try_from(p["pid"].as_u64()?).ok()?,
                    name: p["name"].as_str()?.to_string(),
                    cwd: p["cwd"].as_str().map(std::path::PathBuf::from),
                    started: now - ago,
                    args: p["args"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
            })
            .collect(),
    )
}

/// `gruntas status --watch` (CLI language D9): the same screen, read and
/// drawn again every two seconds, reading no keys; off a terminal, one line
/// saying so, before anything is read. Each read gives the registry 1.5 s.
fn watch(ctx: &mut Ctx, asked: Option<&String>, here: Option<&String>) -> Result<(), Error> {
    if let Some(why) = super::watch::refusal(ctx.format == Format::Human, ctx.io.tty) {
        return Err(fail("no_terminal", why));
    }
    let deadline = Some(std::time::Duration::from_millis(1500));
    let first = read_board(ctx, None, deadline)?;
    let named = match asked.or(here) {
        Some(p) => Some(super::named(
            ctx.io.env,
            super::store_lists().as_ref(),
            p,
            first.projects(),
        )?),
        None => None,
    };
    let only = named.as_ref().map(|k| k.origins.clone());
    let shown = named.as_ref().map(|k| k.shown());
    let (colour, detail) = (ctx.colour, ctx.f.detail);
    let frames = ctx
        .env("GRUNTAS_TEST_WATCH_FRAMES")
        .parse::<usize>()
        .ok()
        .filter(|_| cfg!(debug_assertions));
    let mut first = Some(first);
    let read = || -> super::watch::Read {
        let mut b = match first.take() {
            Some(b) => b,
            None => read_board(ctx, None, deadline)
                .map_err(|e| format!("The board can't be read now: {}", e.fix()))?,
        };
        b.view.scope.project.clone_from(&shown);
        b.only(only.as_deref());
        // What plain `status` says under the screen: machines not read.
        let mut lines = screen(&b, shown.as_deref(), detail, colour);
        let under: Vec<String> = b
            .unopened
            .iter()
            .map(|(_, name, e)| {
                format!(
                    "{}'s status board does not open here: {}",
                    printable(name),
                    printable(e)
                )
            })
            .chain(said(&b.machines, &b.notes))
            .collect();
        for u in under {
            lines.extend(crate::output::ui::wrap(
                &u,
                72,
                &format!("{} ", crate::output::ui::Glyph::Warn.paint(colour)),
                "  ",
            ));
        }
        Ok(lines)
    };
    let mut out = std::io::stdout();
    let rows =
        || crossterm::terminal::size().map_or((80, 24), |(c, r)| (usize::from(c), usize::from(r)));
    super::watch::run(&mut out, read, rows, colour, frames)
        .map_err(|e| fail("terminal_failed", format!("the board stopped: {e}")))
}

/// `gruntas status`'s screen (CLI language D9): line 1 the count of
/// sessions and machines, what is not visible and what to know as `!`
/// lines, the groups, and `→ gruntas status --detail` when rows were left
/// out.
pub(crate) fn screen(
    b: &BoardRead,
    project: Option<&str>,
    detail: bool,
    colour: bool,
) -> Vec<String> {
    screen_lines(
        &b.view,
        b.machines.len(),
        b.not_visible.as_deref(),
        &b.attention,
        b.signed_in,
        project,
        detail,
        colour,
    )
}

/// The screen from what was read: pure, so it is a golden.
#[allow(clippy::too_many_arguments)]
pub(crate) fn screen_lines(
    view: &gruntas_client::board::View,
    machines: usize,
    not_visible: Option<&str>,
    attention: &[String],
    signed_in: bool,
    project: Option<&str>,
    detail: bool,
    colour: bool,
) -> Vec<String> {
    use crate::output::ui::Glyph;
    use gruntas_client::board::sanitise;
    let machines = machines.max(1);
    let mut head = super::board::status_head(view, machines, colour);
    if let Some(p) = project {
        head = crate::output::ui::facts(colour, &[head, format!("showing {}", sanitise(p, 30))]);
    }
    // D15 (onboarding): unseen by the person's other machines leads, with
    // its fix, before anything else.
    let mut lines: Vec<String> = match not_visible {
        Some(why) => [
            super::health::not_visible_lead(&sanitise(why, 200)),
            vec![String::new()],
        ]
        .concat(),
        None => Vec::new(),
    };
    lines.push(head);
    if project.is_some() {
        lines.push(crate::output::paint(
            colour,
            crate::output::DIM,
            "gruntas status --all for every project",
        ));
    }
    let warn = |s: &str| {
        crate::output::ui::wrap(
            &sanitise(s, 400),
            72,
            &format!("{} ", Glyph::Warn.paint(colour)),
            "  ",
        )
    };
    lines.extend(attention.iter().flat_map(|a| warn(a)));
    lines.push(String::new());
    if view.is_empty() {
        lines.push(match (project, signed_in) {
            (Some(p), _) => format!("No sessions on {} yet.", sanitise(p, 40)),
            (None, false) => {
                "No sessions on this machine yet. Start Claude Code or Codex.".to_string()
            }
            (None, true) => {
                "No sessions on your machines yet. Start Claude Code or Codex.".to_string()
            }
        });
    }
    lines.extend(super::board::status_groups(view, detail, colour));
    if !signed_in {
        lines.push(String::new());
        lines.push(crate::output::paint(
            colour,
            crate::output::DIM,
            "Only this machine. See your others: gruntas login",
        ));
    }
    let left_out = view.groups.iter().any(|g| {
        matches!(
            g.group,
            gruntas_client::board::Group::NeedsYou
                | gruntas_client::board::Group::Ready
                | gruntas_client::board::Group::Failed
        ) && g.count > super::board::STATUS_ROWS
    }) || view.groups.iter().any(|g| {
        matches!(
            g.group,
            gruntas_client::board::Group::Running | gruntas_client::board::Group::Quiet
        ) && g.count > 0
    });
    // One next action: being unseen says its own fix, above.
    if not_visible.is_none() && !detail && left_out {
        lines.push(String::new());
        lines.extend(crate::output::ui::hint_lines(
            colour,
            "Show every row",
            "gruntas status --detail",
        ));
    }
    lines
}

/// `gruntas status [project]` (W1 R-BRD-1): the board.
pub(super) fn agents(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let asked = match args {
        [] => None,
        [_] if ctx.f.all => {
            return Err(fail(
                "bad_args",
                "gruntas status takes a project or --all, not both",
            ));
        }
        [p] => Some(p.clone()),
        _ => {
            return Err(fail(
                "bad_args",
                "gruntas status takes at most one project, e.g. gruntas status gruntas",
            ));
        }
    };
    // Inside a repository, its project (D18); --all, every one.
    let here = match &asked {
        None if !ctx.f.all => std::env::current_dir()
            .ok()
            .and_then(|d| super::default_in(&d)),
        _ => None,
    };
    // The live board refuses or runs before anything is printed.
    if ctx.f.watch {
        return watch(ctx, asked.as_ref(), here.as_ref());
    }
    // The machines that joined, until seen here (R-ONB-32): shown first, so
    // a status that cannot read the store still shows them.
    let home = gruntas_api::home::dir(ctx.io.env).ok();
    let joined = home
        .as_deref()
        .map(gruntas_harness::sync::joins::unseen)
        .unwrap_or_default();
    if ctx.format == Format::Human && !joined.is_empty() {
        for line in &joined {
            let _ = writeln!(ctx.io.stdout, "{line}");
        }
        let _ = writeln!(ctx.io.stdout);
        if let Some(home) = &home {
            gruntas_harness::sync::joins::seen(home, &joined);
        }
    }
    // The questions this machine's started sessions hold, then the phone
    // offer and their outcomes not seen yet (the Direction spec, D14, D17):
    // first, as joined machines are.
    if ctx.format == Format::Human
        && let Ok(dir) = gruntas_harness::daemon::dir(ctx.io.env)
    {
        let lines = direction_top(&dir, home.as_deref(), ctx.colour, jiff::Timestamp::now());
        for line in &lines {
            let _ = writeln!(ctx.io.stdout, "{line}");
        }
        if !lines.is_empty() {
            let _ = writeln!(ctx.io.stdout);
        }
    }
    // The board, then the project by D10 named among its sessions' keys and
    // the store's, its sessions under any of its origins.
    let mut b = read_board(ctx, None, None)?;
    let named = match asked.as_ref().or(here.as_ref()) {
        Some(p) => Some(super::named(
            ctx.io.env,
            super::store_lists().as_ref(),
            p,
            b.projects(),
        )?),
        None => None,
    };
    b.view.scope.project = named.as_ref().map(|k| k.shown());
    b.only(named.as_ref().map(|k| &k.origins[..]));
    super::say_notices(ctx);
    let defaulted = named.as_ref().filter(|_| here.is_some());
    let (tree, _) = tree(
        &b.machines,
        named.as_ref().map(|k| &k.origins[..]),
        jiff::Timestamp::now(),
    );
    let unopened_json: Vec<Value> = b
        .unopened
        .iter()
        .map(|(d, n, e)| json!({"device": d, "name": n, "error": e}))
        .collect();
    // The assistant's line and the cluster nudge are the person's and the
    // machine's, not a project's: shown unless a project was named.
    let assistant = if asked.is_none() {
        super::assistant::status_line(ctx)
    } else {
        None
    };
    let said = said(&b.machines, &b.notes);
    if ctx.format != Format::Human {
        let mut data = json!({"projects": tree, "unopened": unopened_json, "said": said, "assistant": assistant.map(|(_, v)| v), "joined": joined, "board": b.view, "attention": b.attention, "notVisible": b.not_visible});
        if let Some(k) = defaulted {
            data["defaulted"] = super::default_json(k);
        }
        let summary = if b.view.len() == 1 {
            "1 agent".to_string()
        } else {
            format!("{} agents", b.view.len())
        };
        return super::sessions::emit_data(ctx, data, summary);
    }
    let colour = ctx.colour;
    let out = &mut *ctx.io.stdout;
    let shown = named.as_ref().map(|k| k.shown());
    let _ = defaulted;
    for line in screen(&b, shown.as_deref(), ctx.f.detail, colour) {
        let _ = writeln!(out, "{line}");
    }
    // Sessions whose remote can't be chosen: the fix (projects D4).
    if b.view
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .any(|r| r.project.as_deref() == Some(gruntas_client::project::UNRESOLVED))
    {
        let _ = writeln!(
            out,
            "{}",
            project_heading(gruntas_client::project::UNRESOLVED)
        );
    }
    for (_, name, e) in &b.unopened {
        let _ = writeln!(
            out,
            "! {}'s status board does not open here: {}",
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
    if asked.is_none()
        && let Some(line) = super::cluster::nudge(ctx)
    {
        let _ = writeln!(ctx.io.stdout, "{line}");
    }
    Ok(())
}

/// The top of `gruntas status` (the Direction spec, D14, D17): each
/// question held here with its age, oldest first; Telegram offered once,
/// with two machines or more and no phone paired, once a question has
/// waited 2 minutes; then the outcomes said to this terminal, each shown
/// once.
fn direction_top(
    dir: &std::path::Path,
    home: Option<&std::path::Path>,
    colour: bool,
    now: jiff::Timestamp,
) -> Vec<String> {
    use gruntas_harness::sync::{outcomes, questions};
    let waiting = questions::waiting(dir, now);
    let mut lines: Vec<String> = waiting
        .iter()
        .map(|w| {
            super::board::question_row(w.age.as_secs(), &w.project, &w.title, &w.question, colour)
        })
        .collect();
    // The device list is read, and the offer's state locked, only once a
    // question has waited long enough to offer: most `status` runs do
    // neither.
    if waiting.iter().any(|w| w.age >= questions::OFFER_AFTER) {
        let devices = home
            .and_then(|h| {
                gruntas_client::keystore::Keystore::new(h)
                    .device_list()
                    .ok()
                    .flatten()
            })
            .map(|c| c.devices().to_vec())
            .unwrap_or_default();
        let (machines, phone) = machines_and_phone(&devices);
        if questions::offer(dir, machines, phone, now) {
            lines.extend(questions::OFFER.map(String::from));
        }
    }
    let said = outcomes::unseen(dir);
    outcomes::seen(dir, &said);
    lines.extend(said.iter().flat_map(|s| s.lines().map(printable)));
    lines
}

/// How many machines the device list holds (the recovery device and
/// browsers are none), and whether a phone (Telegram) is paired, for the
/// phone offer (D17). The list holds no removed device (`Chain::devices`).
fn machines_and_phone(devices: &[gruntas_client::device_chain::Device]) -> (usize, bool) {
    (
        devices
            .iter()
            .filter(|d| d.kind == gruntas_client::device_chain::Kind::Device)
            .count(),
        devices.iter().any(super::telegram::is_telegram),
    )
}

/// The fix for the sessions whose remote can't be chosen (projects D4),
/// said under the board when it shows any.
fn project_heading(project: &str) -> String {
    match project {
        gruntas_client::project::UNRESOLVED => format!(
            "{}, pick a remote: gruntas project remote <name>",
            gruntas_client::project::UNRESOLVED
        ),
        p => printable(p),
    }
}

/// The keys every session on `machines` is filed under: what a project
/// argument is named among (D10), with the records and lists.
#[cfg(unix)]
pub(crate) fn projects_of(machines: &[Machine]) -> Vec<String> {
    let mut v: Vec<String> = machines
        .iter()
        .flat_map(|m| m.board.tasks.iter().map(project_of))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// `machines`' sessions as `gruntas status --json` gives them: by project,
/// `only` that one when given, then machine, then parent session; and how
/// many sessions that is. "Quiet for" is as of `now`.
pub(crate) fn tree(
    machines: &[Machine],
    only: Option<&[String]>,
    now: jiff::Timestamp,
) -> (Vec<Value>, usize) {
    // Project → machine (by its place in `machines`) → its Tasks.
    let mut projects: BTreeMap<String, BTreeMap<usize, Vec<&Task>>> = BTreeMap::new();
    for (i, m) in machines.iter().enumerate() {
        for t in &m.board.tasks {
            let p = project_of(t);
            if only.is_none_or(|o| o.contains(&p)) {
                projects.entry(p).or_default().entry(i).or_default().push(t);
            }
        }
    }
    let session = |m: &Machine, t: &Task| {
        let g = &t.metadata.gruntas;
        let mut v = json!({
            "id": t.id,
            "state": t.status.state,
            "health": g.health.as_ref().map_or(Health::Unknown, |h| h.value),
            "quietForSeconds": quiet(m, t, now).map(|q| q.as_secs()),
            "summary": t.status.message.as_ref().map(|s| s.summary()),
            "lastActivity": g.last_activity.as_ref().map(|l| &l.value),
            "harness": g.harness.as_ref().map(|h| &h.value),
        });
        // The monorepo member it works in (projects D16): a label only.
        if let Some(p) = &g.package {
            v["package"] = json!(p.value);
        }
        v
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
                    json!({"device": m.device, "name": m.name, "handle": m.handle, "health": m.health, "publishedAt": m.board.published_at, "live": m.live.is_some(), "lastKnownSeconds": last_known(m, now).map(|d| d.as_secs()), "needsUpdate": m.needs_update, "sessions": sessions})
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
            return Err(crate::output::errors::nothing_called(
                none,
                &printable(target),
            ));
        }
        _ => {
            return Err(fail(
                "ambiguous_session",
                format!(
                    "'{}' names more than one session: give more of its id",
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
        let (_, (machines, ..)) = read(ctx, &k, "the god agent")?;
        let (m, s, device) = holder(&machines, session, "no session")?;
        if m.health != Health::Serving {
            return Err(crate::output::errors::machine_silent(
                &m.shown(),
                "so it was not asked",
            ));
        }
        let a = super::synced::announcer(ctx, false)?;
        let answer = god::ask(&a, &device, &m.shown(), &command(s.clone()), god::ASK_WAIT)
            .map_err(|(code, why)| fail(&code, why))?;
        Ok((m.shown(), answer))
    })
}

/// `gruntas ping <machine|session>`.
pub(super) fn ping(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [target] = args else {
        return Err(fail(
            "bad_args",
            "gruntas ping takes one machine or session, e.g. gruntas ping laptop: gruntas machines and gruntas status list them",
        ));
    };
    let k = keys(ctx)?;
    // A machine by what it answers to (D8) or its id, else a session on
    // the boards.
    let api = signed(ctx, &k, "gruntas ping")?;
    let named = super::synced::named(ctx, &k, &api);
    let (api, device, session) = match find_device(&k.chain, &named, target) {
        Ok(Some(d)) => (api, d.id(), None),
        Ok(None) => {
            let (api, (machines, ..)) = read(ctx, &k, "gruntas ping")?;
            // Neither a machine nor a session: D8's refusal, listing what
            // the machines answer to.
            let (_, s, d) = holder(&machines, target, "no machine or session").map_err(|e| {
                match named.resolve(target) {
                    Err(d8) if e.code() == "no_agent" => fail(
                        "no_agent",
                        format!("{} It names no session either.", printable(&d8.to_string())),
                    ),
                    _ => e,
                }
            })?;
            (api, d, Some(s.clone()))
        }
        Err(e) => return Err(e),
    };
    let name = named
        .shown(&device.to_string())
        .map_or_else(|| name_of(&k, &device.to_string()), |n| printable(&n));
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
        let mut e = crate::output::errors::machine_silent(&name, &seen);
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
            "gruntas: pinged {name}, it answers at its next presence refresh, within about 10 s (waiting up to {} s)…",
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
    let mut a = match args {
        [] => json!({}),
        [p] => json!({ "project": given(p) }),
        [p, l] => json!({ "project": given(p), "list": given(l) }),
        [p, l, page] => json!({ "project": given(p), "list": given(l), "page": page }),
        _ => {
            return Err(fail(
                "bad_args",
                "gruntas lists takes at most a project, a list's key and a page, e.g. gruntas lists gruntas integration/x",
            ));
        }
    };
    if ctx.f.all {
        if !a["project"].is_null() {
            return Err(fail(
                "bad_args",
                "gruntas lists takes a project or --all, not both: - in its place with --all reads every project's",
            ));
        }
        a["all"] = json!(true);
    }
    // Inside a repository, its project (D18).
    let here = std::env::current_dir().ok();
    let (text, data) = crate::mcp::lists::read(ctx.io.env, &a, false, here.as_deref())?;
    super::say_notices(ctx);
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

/// What `changes_every` read: each machine's answer; "last known <age>
/// ago" by device for each machine read from the store whose head is not
/// fresh; and the key each session on a board is filed under, by its id,
/// which tells an older daemon's change's project (projects R-PRJ-16).
pub(crate) struct Changes {
    pub(crate) asked: Vec<Asked>,
    pub(crate) last_known: BTreeMap<String, String>,
    pub(crate) projects: BTreeMap<String, String>,
}

/// gruntas-mcp's gruntas_changes (central state D21, R-CST-17) and
/// `gruntas project activity`: each machine whose change log is in the
/// store answered from it after `since` its device, with nothing sent;
/// every other asked, as `ask_every`.
pub(crate) fn changes_every(since: impl Fn(&str) -> String + Sync) -> Result<Changes, Error> {
    let now = jiff::Timestamp::now();
    let mut known = BTreeMap::new();
    let (_, asked, machines) = ask_where(
        |_, _| true,
        |m| {
            Some(match m.changes.clone()? {
                Ok(log) => Ok(HostAnswer::Changes(
                    gruntas_harness::sync::god::changes::after(log, &since(&m.device)),
                )),
                Err(why) => Err((
                    "machine_unknown".to_string(),
                    format!("{}: {why}", m.shown()),
                )),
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
    let projects = machines
        .iter()
        .flat_map(|m| m.board.tasks.iter().map(|t| (t.id.clone(), project_of(t))))
        .collect();
    Ok(Changes {
        asked,
        last_known: known,
        projects,
    })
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
        let (_, (mut machines, mut unopened, ..)) = read(ctx, &k, "the god agent")?;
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
                                m.shown()
                            )),
                            None => unknown(format!("{}'s board names no device id", m.shown())),
                            Some(d) => {
                                god::ask(a, &d, &m.shown(), &command(&m.device), god::ASK_WAIT)
                            }
                        };
                        (m.shown(), m.device.clone(), answer)
                    })
                })
                .collect();
            threads
                .into_iter()
                .zip(&machines)
                .map(|(t, m)| {
                    t.join().unwrap_or_else(|_| {
                        (
                            m.shown(),
                            m.device.clone(),
                            Err((
                                "machine_unknown".into(),
                                format!("asking {} failed here", m.shown()),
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

    /// The Direction spec, D14: the top of `gruntas status` shows each held
    /// question with its age, then the outcomes said to this terminal, each
    /// once; the question waits on.
    #[test]
    fn u09_status_tops_with_held_questions_and_unseen_outcomes() {
        use gruntas_client::direction::fake::{self, FakeHeld, SESSION};
        use gruntas_client::direction::{HeldQuestion, QuestionHold};
        use gruntas_harness::sync::{outcomes, questions};
        let dir = std::env::temp_dir().join(format!("gruntas-u09-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at: jiff::Timestamp = "2026-12-19T09:00:00Z".parse().unwrap();
        let hold = questions::Hold::with_clock(
            dir.clone(),
            std::sync::Arc::new(FakeHeld::with(vec![fake::held_session()])),
            Box::new(move || at),
        );
        let question = gruntas_client::protocol::Question {
            id: "q".into(),
            header: String::new(),
            question: "Merge it?".into(),
            options: Vec::new(),
            multi_select: false,
            secret: false,
        };
        hold.hold(HeldQuestion {
            session: SESSION.into(),
            title: "Fix the login test".into(),
            request: "r1".into(),
            question,
        });
        outcomes::keep(
            &dir,
            "✓ \"Tidy the readme\" is done: https://github.com/acme/shop/pull/7",
        )
        .unwrap();
        let later = at + jiff::SignedDuration::from_mins(4);
        let top = direction_top(&dir, None, false, later);
        assert_eq!(top.len(), 2, "{top:?}");
        assert!(
            top[0].starts_with("  ? 4m")
                && top[0].contains("\"Fix the login test\" asks: Merge it?"),
            "{top:?}"
        );
        assert_eq!(
            top[1],
            "✓ \"Tidy the readme\" is done: https://github.com/acme/shop/pull/7"
        );
        let again = direction_top(&dir, None, false, later);
        assert_eq!(
            again.len(),
            1,
            "the outcome shown once, the question still waiting: {again:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D17: the offer counts machines, not the recovery device nor a
    /// browser, and a Telegram browser is the phone.
    #[test]
    fn u09_the_offer_counts_machines_and_sees_the_phone() {
        use gruntas_client::device_chain::{Device, Kind};
        let device = |kind, name: &str, n: u8| Device {
            kind,
            name: name.into(),
            os: "linux".into(),
            device: gruntas_client::e2e::DevicePublic([n; 32]),
            signing: gruntas_client::e2e::SigningPublic([n; 32]),
            added: u64::from(n),
        };
        let one = vec![
            device(Kind::Recovery, "recovery", 1),
            device(Kind::Device, "studio", 2),
            device(Kind::Browser, "Chrome on studio", 3),
        ];
        assert_eq!(machines_and_phone(&one), (1, false));
        let two = [one.clone(), vec![device(Kind::Device, "laptop", 4)]].concat();
        assert_eq!(machines_and_phone(&two), (2, false));
        let paired = [two, vec![device(Kind::Browser, "Telegram on Pixel", 5)]].concat();
        assert_eq!(machines_and_phone(&paired), (2, true));
    }

    /// PJ02 (projects D3, D4, D6): `gruntas status` heads a session outside
    /// git `not a repo` and one whose remote can't be chosen with the fix;
    /// `(no project)` and a bare `local` are gone.
    #[test]
    fn pj02_status_heads_not_a_repo_and_unresolved_with_the_fix() {
        let mut outside = task("a", TaskState::Working, "claude", None, "x");
        outside.metadata.gruntas.project = None;
        let mut unresolved = task("b", TaskState::Working, "claude", None, "y");
        unresolved.metadata.gruntas.project =
            Some(Field::harness(gruntas_client::project::UNRESOLVED.into()));
        let tasks = [
            outside,
            unresolved,
            task("c", TaskState::Working, "claude", None, "z"),
        ];
        let groups: Vec<String> = tasks.iter().map(project_of).collect();
        assert_eq!(groups, ["not a repo", "unresolved", "github.com/acme/app"]);
        let headings: Vec<String> = groups.iter().map(|g| project_heading(g)).collect();
        assert_eq!(
            headings,
            [
                "not a repo",
                "unresolved, pick a remote: gruntas project remote <name>",
                "github.com/acme/app"
            ]
        );
        assert!(
            headings
                .iter()
                .all(|h| !h.contains("(no project)") && h != "local")
        );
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
            handle: Some("laptop".into()),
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
        // The board (W1 D2): the chain's newest session alone is a row.
        let m = &machines[0];
        let sessions: Vec<gruntas_client::board::Session> = m
            .board
            .tasks
            .iter()
            .map(|t| {
                gruntas_client::board::Session::of_task(
                    t,
                    &m.device,
                    &m.name,
                    quiet(m, t, now),
                    now,
                )
            })
            .collect();
        let v = gruntas_client::board::sort(
            &sessions,
            gruntas_client::board::Scope {
                project: None,
                this_machine_only: false,
            },
            now,
        );
        let ids: Vec<&str> = v
            .groups
            .iter()
            .flat_map(|g| &g.rows)
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, ["c", "x"]);
    }
}
