//! Reading threads back: the listing, one session in full, and the id a
//! caller's reference resolves to.

use crate::{StoreError, other};
use rusqlite::{Connection, OptionalExtension, Row};
use std::collections::HashMap;

/// The names a harness or provider was stored under before the rename
/// (D14), new name first: a row written under the old one reads as the new.
/// `krowk` is historical — gruntas's own sessions, stored before it was
/// renamed — and is never written again.
const RENAMED: &[(&str, &str)] = &[("gruntas", "krowk")];

/// The name rows written before the rename hold for `name`: its old name,
/// or `name` itself when it never had another.
pub fn former_name(name: &str) -> &str {
    RENAMED
        .iter()
        .find(|(now, _)| *now == name)
        .map_or(name, |(_, was)| was)
}

/// The name a stored harness or provider reads as: its new name when it is
/// an old one, else itself.
pub fn current_name(name: &str) -> &str {
    RENAMED
        .iter()
        .find(|(_, was)| *was == name)
        .map_or(name, |(now, _)| now)
}

const SESSION_LIST: &str = "WITH page AS (SELECT s.id AS pid FROM session s LEFT JOIN worktree w ON w.id = s.worktree_id LEFT JOIN (SELECT session_id, MIN(id) AS id FROM session_binding GROUP BY session_id) one ON one.session_id = s.id LEFT JOIN session_binding b ON b.id = one.id WHERE (?1 = '' OR COALESCE(b.harness, s.harness) IN (?1, ?4)) AND (?2 = '' OR w.path = ?2) AND (?5 IS NULL OR s.worktree_id IN (SELECT value FROM json_each(?5))) ORDER BY s.time_updated DESC LIMIT ?3) SELECT s.id, s.title, s.model, s.provider, s.harness, s.directory, s.time_created, s.time_updated, w.path, b.harness, b.provider, b.foreign_session_id, COALESCE(t.n, 0), COALESCE(t.sum_in, 0), COALESCE(t.sum_out, 0), COALESCE(t.sum_total, 0), COALESCE(t.sum_cread, 0), COALESCE(t.sum_cwrite, 0), COALESCE(t.sum_reason, 0) FROM session s JOIN page ON page.pid = s.id LEFT JOIN worktree w ON w.id = s.worktree_id LEFT JOIN (SELECT session_id, MIN(id) AS id FROM session_binding GROUP BY session_id) one ON one.session_id = s.id LEFT JOIN session_binding b ON b.id = one.id LEFT JOIN (SELECT session_id, COUNT(*) AS n, SUM(cost_input_tokens) AS sum_in, SUM(cost_output_tokens) AS sum_out, SUM(cost_total_tokens) AS sum_total, SUM(cost_cache_read_tokens) AS sum_cread, SUM(cost_cache_write_tokens) AS sum_cwrite, SUM(cost_reasoning_tokens) AS sum_reason FROM turn WHERE session_id IN (SELECT pid FROM page) GROUP BY session_id) t ON t.session_id = s.id ORDER BY s.time_updated DESC";

pub const DEFAULT_SESSION_PAGE: i64 = 50;

/// The (provider, model) a turn is priced by: its last assistant message
/// naming a real model, else the session's. Claude writes `<synthetic>` on
/// messages no model produced, which name no price. A scalar subquery per
/// turn, answered from idx_message_turn alone (it covers every column read
/// here), so a page of sessions reads only its own turns and no message rows.
const TURN_MODEL_FROM: &str = "FROM message m WHERE m.turn_id = t.id AND m.role = 'assistant' AND m.model != '' AND m.model NOT LIKE '<%>' ORDER BY m.seq DESC LIMIT 1";

/// A session's turns summed per (provider, model) — the pair a price is
/// looked up by — and split by whether the source reported the dollars.
/// Ledger turns something else already accounts for — a transcript, or an
/// earlier export — are left out: they count once, there.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CostGroup {
    pub provider: String,
    pub model: String,
    /// The source stated a cost above 0 for these turns; `usd_micros` is its
    /// sum. opencode writes 0 for a model it cannot price, so a stated 0 is
    /// no statement — those turns are priced from their tokens instead.
    pub reported: bool,
    pub turns: i64,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub reasoning: i64,
    pub usd_micros: i64,
}

/// Cost groups for the given sessions, keyed by session id. With no ids,
/// every session in the store.
pub fn cost_groups(
    conn: &Connection,
    session_ids: &[String],
) -> Result<HashMap<String, Vec<CostGroup>>, StoreError> {
    let base = format!(
        "SELECT t.session_id, COALESCE((SELECT m.provider {TURN_MODEL_FROM}), s.provider), COALESCE((SELECT m.model {TURN_MODEL_FROM}), s.model), \
         COALESCE(t.cost_usd_micros, 0) > 0, COUNT(*), SUM(t.cost_input_tokens), SUM(t.cost_output_tokens), SUM(t.cost_cache_read_tokens), \
         SUM(t.cost_cache_write_tokens), SUM(t.cost_reasoning_tokens), COALESCE(SUM(CASE WHEN t.cost_usd_micros > 0 THEN t.cost_usd_micros END), 0) \
         FROM turn t JOIN session s ON s.id = t.session_id WHERE t.status NOT IN ('{observed}', '{duplicate}')",
        observed = crate::STATUS_OBSERVED,
        duplicate = crate::STATUS_DUPLICATE,
    );
    let mut out: HashMap<String, Vec<CostGroup>> = HashMap::new();
    let mut run = |sql: &str, ids: &[String]| -> Result<(), StoreError> {
        let mut st = conn.prepare(sql).map_err(|e| other("cost groups", e))?;
        let rows = st
            .query_map(rusqlite::params_from_iter(ids.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    CostGroup {
                        provider: string(r, 1)?,
                        model: string(r, 2)?,
                        reported: r.get(3)?,
                        turns: r.get(4)?,
                        input: r.get(5)?,
                        output: r.get(6)?,
                        cache_read: r.get(7)?,
                        cache_write: r.get(8)?,
                        reasoning: r.get(9)?,
                        usd_micros: r.get(10)?,
                    },
                ))
            })
            .map_err(|e| other("cost groups", e))?;
        for row in rows {
            let (sid, g) = row.map_err(|e| other("scan cost group", e))?;
            out.entry(sid).or_default().push(g);
        }
        Ok(())
    };
    const GROUP_BY: &str = " GROUP BY 1, 2, 3, 4 ORDER BY 1, 2, 3, 4";
    if session_ids.is_empty() {
        run(&format!("{base}{GROUP_BY}"), &[])?;
    }
    // Chunked under SQLite's bound-parameter limit.
    for chunk in session_ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        run(
            &format!("{base} AND t.session_id IN ({marks}){GROUP_BY}"),
            chunk,
        )?;
    }
    Ok(out)
}

/// One row of the listing: the session, its first binding, and its turns summed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub model: String,
    pub provider: String,
    /// The first binding's harness when there is one, else the session's.
    pub harness: String,
    pub directory: String,
    pub time_created: i64,
    pub time_updated: i64,
    pub worktree_path: String,
    pub binding_harness: String,
    pub binding_provider: String,
    pub foreign_session_id: String,
    pub turn_count: i64,
    pub sum_input: i64,
    pub sum_output: i64,
    pub sum_total: i64,
    pub sum_cache_read: i64,
    pub sum_cache_write: i64,
    pub sum_reasoning: i64,
}

fn string(r: &Row, i: usize) -> rusqlite::Result<String> {
    Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default())
}

/// Newest first. `limit` 0 is the default page, -1 is everything.
pub fn list_sessions(
    conn: &Connection,
    harness: &str,
    worktree: &str,
    limit: i64,
) -> Result<Vec<SessionRow>, StoreError> {
    list_sessions_in(conn, harness, worktree, None, limit)
}

/// `list_sessions`, with `worktrees` (ids, as `worktrees` gives them) the
/// only ones listed when given: a project's sessions are those of its
/// worktrees (projects R-PRJ-6).
pub fn list_sessions_in(
    conn: &Connection,
    harness: &str,
    worktree: &str,
    worktrees: Option<&[String]>,
    limit: i64,
) -> Result<Vec<SessionRow>, StoreError> {
    let only = worktrees.map(|w| serde_json::to_string(w).expect("ids encode"));
    let limit = match limit {
        0 => DEFAULT_SESSION_PAGE,
        -1 => -1,
        n if n > 0 => n,
        n => {
            return Err(StoreError::Other(format!(
                "store: list sessions: bad limit {n} (want -1 for all, 0 for the default page, or a positive page)"
            )));
        }
    };
    let mut stmt = conn
        .prepare(SESSION_LIST)
        .map_err(|e| other("list sessions", e))?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                current_name(harness),
                worktree,
                limit,
                former_name(current_name(harness)),
                only
            ],
            |r| {
                let mut row = SessionRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    model: r.get(2)?,
                    provider: r.get(3)?,
                    harness: r.get(4)?,
                    directory: r.get(5)?,
                    time_created: r.get(6)?,
                    time_updated: r.get(7)?,
                    worktree_path: string(r, 8)?,
                    binding_harness: string(r, 9)?,
                    binding_provider: string(r, 10)?,
                    foreign_session_id: string(r, 11)?,
                    turn_count: r.get(12)?,
                    sum_input: r.get(13)?,
                    sum_output: r.get(14)?,
                    sum_total: r.get(15)?,
                    sum_cache_read: r.get(16)?,
                    sum_cache_write: r.get(17)?,
                    sum_reasoning: r.get(18)?,
                };
                if !row.binding_harness.is_empty() {
                    row.harness = row.binding_harness.clone();
                }
                row.harness = current_name(&row.harness).to_string();
                row.binding_provider = current_name(&row.binding_provider).to_string();
                Ok(row)
            },
        )
        .map_err(|e| other("list sessions", e))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| other("scan session row", e))
}

/// One worktree row: where sessions ran, and the common git directory
/// recorded for it ('' where none was read).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeRow {
    pub id: String,
    pub path: String,
    pub common_dir: String,
}

/// Every worktree in the store.
pub fn worktrees(conn: &Connection) -> Result<Vec<WorktreeRow>, StoreError> {
    let mut st = conn
        .prepare("SELECT id, path, common_dir FROM worktree ORDER BY path")
        .map_err(|e| other("list worktrees", e))?;
    let rows = st
        .query_map([], |r| {
            Ok(WorktreeRow {
                id: r.get(0)?,
                path: r.get(1)?,
                common_dir: r.get(2)?,
            })
        })
        .map_err(|e| other("list worktrees", e))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| other("scan worktree row", e))
}

/// One turn as the ledger counts it (projects D21): its session, the
/// worktree that session started in, when it ran, what it ran on and its
/// tokens. Turns something else already accounts for (a ledger row a
/// transcript observed, or an export's duplicate) are left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LedgerTurn {
    pub session_id: String,
    pub worktree_path: String,
    pub common_dir: String,
    /// Milliseconds since the Unix epoch: when the turn started and when
    /// it last moved, from its first and last messages' own times (the
    /// transcript's `timestamp`, opencode's `time.created`, or a native log
    /// event's UUIDv7 id); a turn whose messages carry none (a source that
    /// records no time), the time it was stored instead.
    pub started_ms: i64,
    pub ended_ms: i64,
    pub provider: String,
    pub model: String,
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub reasoning: i64,
    /// The source's own figure, when it stated one above 0.
    pub usd_micros: Option<i64>,
}

/// A message's own time, in milliseconds since the Unix epoch: the RFC
/// 3339 `timestamp` a Claude transcript line carries, the `time.created`
/// opencode's message data holds, as SQL reads them.
const MESSAGE_TIME: &str = "CASE WHEN json_valid(m.raw_json) THEN COALESCE(CAST(ROUND((julianday(json_extract(m.raw_json, '$.timestamp')) - 2440587.5) * 86400000.0) AS INTEGER), CAST(json_extract(m.raw_json, '$.time.created') AS INTEGER)) END";

/// A message whose foreign id is a UUIDv7, as SQL tells it.
const UUID7: &str = "(length(m.foreign_id) = 36 AND substr(m.foreign_id, 15, 1) = '7')";

/// The milliseconds a UUIDv7 holds (RFC 9562), as a native log event's id
/// is one.
fn uuid7_ms(id: &str) -> Option<i64> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    (hex.len() == 32 && hex.as_bytes()[12] == b'7')
        .then(|| i64::from_str_radix(&hex[..12], 16).ok())
        .flatten()
}

/// Every turn stored since `since_ms` (by the time it was stored, which is
/// never before it ran) as the ledger counts it: a superset of the turns
/// that ran since then, which the caller narrows by `started_ms`.
pub fn ledger_turns(conn: &Connection, since_ms: i64) -> Result<Vec<LedgerTurn>, StoreError> {
    // A turn's span is its first and last messages that carry a time of
    // their own, read in order from idx_message_turn_seq, stopping at the
    // first that does.
    let timed = format!("m.turn_id = t.id AND ({MESSAGE_TIME} > 0 OR {UUID7})");
    let end = |order: &str| {
        format!(
            "(SELECT {MESSAGE_TIME} FROM message m WHERE {timed} ORDER BY m.seq {order} LIMIT 1), (SELECT COALESCE(m.foreign_id, '') FROM message m WHERE {timed} ORDER BY m.seq {order} LIMIT 1)"
        )
    };
    let sql = format!(
        "SELECT t.session_id, COALESCE(w.path, ''), COALESCE(w.common_dir, ''), t.time_created, t.time_updated, \
         COALESCE((SELECT m.provider {TURN_MODEL_FROM}), s.provider), COALESCE((SELECT m.model {TURN_MODEL_FROM}), s.model), \
         t.cost_input_tokens, t.cost_output_tokens, t.cost_cache_read_tokens, t.cost_cache_write_tokens, t.cost_reasoning_tokens, t.cost_usd_micros, \
         {first}, {last} \
         FROM turn t JOIN session s ON s.id = t.session_id LEFT JOIN worktree w ON w.id = s.worktree_id \
         WHERE t.time_updated >= ?1 AND t.status NOT IN ('{observed}', '{duplicate}') ORDER BY t.session_id, t.seq",
        first = end("ASC"),
        last = end("DESC"),
        observed = crate::STATUS_OBSERVED,
        duplicate = crate::STATUS_DUPLICATE,
    );
    let mut st = conn.prepare(&sql).map_err(|e| other("ledger turns", e))?;
    let rows = st
        .query_map([since_ms], |r| {
            let own = |time: Option<i64>, foreign: String| {
                time.filter(|t| *t > 0).or_else(|| uuid7_ms(&foreign))
            };
            let (first, last) = (
                own(r.get(13)?, string(r, 14)?),
                own(r.get(15)?, string(r, 16)?),
            );
            let created: i64 = r.get(3)?;
            let (started_ms, ended_ms) = match (first, last) {
                (Some(a), Some(b)) => (a.min(b), a.max(b)),
                (Some(a), None) | (None, Some(a)) => (a, a),
                (None, None) => (created, r.get::<_, i64>(4)?.max(created)),
            };
            Ok(LedgerTurn {
                session_id: r.get(0)?,
                worktree_path: r.get(1)?,
                common_dir: r.get(2)?,
                started_ms,
                ended_ms,
                provider: string(r, 5)?,
                model: string(r, 6)?,
                input: r.get(7)?,
                output: r.get(8)?,
                cache_read: r.get(9)?,
                cache_write: r.get(10)?,
                reasoning: r.get(11)?,
                usd_micros: r.get::<_, Option<i64>>(12)?.filter(|u| *u > 0),
            })
        })
        .map_err(|e| other("ledger turns", e))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| other("scan ledger turn", e))
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// The foreign id `provider` knows the session `session_id` by, if it has
/// a binding there: for a native session stored before its row took its
/// log's id, the log id `gruntas sync host` and `--resume` need.
pub fn foreign_session_id(
    conn: &Connection,
    session_id: &str,
    provider: &str,
) -> Result<Option<String>, StoreError> {
    conn.query_row(
        "SELECT foreign_session_id FROM session_binding WHERE session_id = ? AND provider IN (?, ?) ORDER BY id LIMIT 1",
        [session_id, provider, former_name(provider)],
        |r| r.get(0),
    )
    .optional()
    .map_err(|e| other("find foreign session id", e))
}

/// A caller's reference as one session id: the id itself, a foreign session
/// id, or an id prefix of at least 8 characters. Several matches are refused
/// by name, never guessed between.
pub fn resolve_session_id(conn: &Connection, reference: &str) -> Result<String, StoreError> {
    let r = reference.trim();
    if r.is_empty() {
        return Err(StoreError::NotFound(
            "store: pass a session id: `gruntas sessions show <id>`".into(),
        ));
    }
    if let Some(id) = conn
        .query_row("SELECT id FROM session WHERE id = ?", [r], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .map_err(|e| other("resolve session", e))?
    {
        return Ok(id);
    }
    let bindings: Vec<(String, String)> = conn
        .prepare("SELECT session_id, provider FROM session_binding WHERE foreign_session_id = ? ORDER BY provider, session_id")
        .and_then(|mut s| s.query_map([r], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
        .map_err(|e| other("resolve session", e))?;
    let mut unique: Vec<(String, String)> = Vec::new();
    for (sid, provider) in bindings {
        if !unique.iter().any(|(u, _)| *u == sid) {
            unique.push((sid, provider));
        }
    }
    match unique.len() {
        0 => {}
        1 => return Ok(unique.remove(0).0),
        n => {
            let mut msg = format!("store: {r:?} is ambiguous ({n} sessions):");
            for (sid, provider) in &unique {
                msg += &format!("\n  {sid}  {provider}");
            }
            return Err(StoreError::Ambiguous {
                message: msg,
                ids: unique.into_iter().map(|(s, _)| s).collect(),
            });
        }
    }
    if r.chars().count() < 8 {
        return Err(StoreError::NotFound(format!(
            "store: {r:?} matches no session — pass a full id, an id prefix of at least 8 chars, or a foreign session id"
        )));
    }
    let candidates: Vec<(String, String)> = conn
        .prepare("SELECT id, title FROM session WHERE id LIKE ? ESCAPE '\\' ORDER BY id LIMIT 11")
        .and_then(|mut s| {
            s.query_map([format!("{}%", escape_like(r))], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect()
        })
        .map_err(|e| other("resolve session", e))?;
    match candidates.len() {
        0 => Err(StoreError::NotFound(format!(
            "store: {r:?} matches no session"
        ))),
        1 => Ok(candidates[0].0.clone()),
        n => {
            let mut msg = if n > 10 {
                format!(
                    "store: {r:?} is ambiguous (more than 10 sessions, showing first 10 — refine the prefix):"
                )
            } else {
                format!("store: {r:?} is ambiguous ({n} sessions):")
            };
            let shown: Vec<&(String, String)> = candidates.iter().take(10).collect();
            for (id, title) in &shown {
                let title = cell(title);
                msg += &format!(
                    "\n  {id}  {}",
                    if title.is_empty() {
                        "(untitled)"
                    } else {
                        &title
                    }
                );
            }
            Err(StoreError::Ambiguous {
                message: msg,
                ids: shown.into_iter().map(|(id, _)| id.clone()).collect(),
            })
        }
    }
}

/// A caller's text folded to one terminal-safe row: an escape sequence or a
/// bidi override in a title must not repaint the ambiguity list.
fn cell(s: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.trim().chars() {
        if c.is_whitespace() {
            space = true;
        } else if c.is_control()
            || matches!(c, '\u{feff}' | '\u{200b}'..='\u{200c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnDetail {
    pub seq: i64,
    pub status: String,
    /// The pair this turn is priced by; see `cost_groups`.
    pub provider: String,
    pub model: String,
    pub input: i64,
    pub output: i64,
    pub total: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub reasoning: i64,
    pub usd_micros: Option<i64>,
    pub time_created: i64,
    pub time_updated: i64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartDetail {
    pub seq: i64,
    pub kind: String,
    pub tool_call_id: String,
    pub signature: String,
    pub data: String,
    pub foreign_id: String,
    /// For a tool result: the tool its call named, or "unknown tool".
    pub tool_name: String,
    pub linked: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageDetail {
    pub seq: i64,
    pub role: String,
    pub provider: String,
    pub model: String,
    pub foreign_id: String,
    pub time_created: i64,
    pub parts: Vec<PartDetail>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionDetail {
    pub session: SessionRow,
    pub turns: Vec<TurnDetail>,
    pub messages: Vec<MessageDetail>,
}

/// One session in full, read in one transaction so it is one moment's view.
pub fn load_session_detail(
    conn: &Connection,
    session_id: &str,
) -> Result<SessionDetail, StoreError> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| other("load session", e))?;
    let mut session = tx
        .query_row(
            "SELECT s.id, s.title, s.model, s.provider, s.harness, s.directory, s.time_created, s.time_updated, w.path, \
             (SELECT b.harness FROM session_binding b WHERE b.session_id = s.id ORDER BY b.id LIMIT 1), \
             (SELECT b.provider FROM session_binding b WHERE b.session_id = s.id ORDER BY b.id LIMIT 1), \
             (SELECT b.foreign_session_id FROM session_binding b WHERE b.session_id = s.id ORDER BY b.id LIMIT 1) \
             FROM session s LEFT JOIN worktree w ON w.id = s.worktree_id WHERE s.id = ?",
            [session_id],
            |r| {
                Ok(SessionRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    model: r.get(2)?,
                    provider: r.get(3)?,
                    harness: r.get(4)?,
                    directory: r.get(5)?,
                    time_created: r.get(6)?,
                    time_updated: r.get(7)?,
                    worktree_path: string(r, 8)?,
                    binding_harness: string(r, 9)?,
                    binding_provider: string(r, 10)?,
                    foreign_session_id: string(r, 11)?,
                    ..SessionRow::default()
                })
            },
        )
        .optional()
        .map_err(|e| other("load session", e))?
        .ok_or_else(|| StoreError::NotFound(format!("store: no session {session_id:?}")))?;
    if !session.binding_harness.is_empty() {
        session.harness = session.binding_harness.clone();
    }
    session.harness = current_name(&session.harness).to_string();
    session.binding_provider = current_name(&session.binding_provider).to_string();

    let turns: Vec<TurnDetail> = tx
        .prepare(&format!("SELECT t.seq, t.status, t.cost_input_tokens, t.cost_output_tokens, t.cost_total_tokens, t.cost_cache_read_tokens, t.cost_cache_write_tokens, t.cost_reasoning_tokens, t.cost_usd_micros, t.time_created, t.time_updated, \
             (SELECT m.provider {TURN_MODEL_FROM}), (SELECT m.model {TURN_MODEL_FROM}) FROM turn t WHERE t.session_id = ? ORDER BY t.seq"))
        .and_then(|mut s| {
            s.query_map([session_id], |r| {
                Ok(TurnDetail {
                    seq: r.get(0)?,
                    status: r.get(1)?,
                    input: r.get(2)?,
                    output: r.get(3)?,
                    total: r.get(4)?,
                    cache_read: r.get(5)?,
                    cache_write: r.get(6)?,
                    reasoning: r.get(7)?,
                    usd_micros: r.get(8)?,
                    time_created: r.get(9)?,
                    time_updated: r.get(10)?,
                    provider: string(r, 11)?,
                    model: string(r, 12)?,
                })
            })?
            .collect()
        })
        .map_err(|e| other("load turns", e))?;
    let mut turns = turns;
    for t in &mut turns {
        if t.model.is_empty() {
            (t.provider, t.model) = (session.provider.clone(), session.model.clone());
        }
    }
    session.turn_count = turns.len() as i64;
    for t in &turns {
        session.sum_input += t.input;
        session.sum_output += t.output;
        session.sum_total += t.total;
        session.sum_cache_read += t.cache_read;
        session.sum_cache_write += t.cache_write;
        session.sum_reasoning += t.reasoning;
    }

    let messages: Vec<(String, MessageDetail)> = tx
        .prepare("SELECT id, seq, role, provider, model, foreign_id, time_created FROM message WHERE session_id = ? ORDER BY seq")
        .and_then(|mut s| {
            s.query_map([session_id], |r| {
                Ok((
                    r.get(0)?,
                    MessageDetail {
                        seq: r.get(1)?,
                        role: r.get(2)?,
                        provider: r.get(3)?,
                        model: r.get(4)?,
                        foreign_id: string(r, 5)?,
                        time_created: r.get(6)?,
                        parts: Vec::new(),
                    },
                ))
            })?
            .collect()
        })
        .map_err(|e| other("load messages", e))?;

    let parts: Vec<(String, PartDetail)> = tx
        .prepare("SELECT message_id, seq, type, tool_call_id, signature, data, foreign_id FROM part WHERE session_id = ? ORDER BY message_id, seq")
        .and_then(|mut s| {
            s.query_map([session_id], |r| {
                Ok((
                    r.get(0)?,
                    PartDetail {
                        seq: r.get(1)?,
                        kind: r.get(2)?,
                        tool_call_id: string(r, 3)?,
                        signature: string(r, 4)?,
                        data: r.get(5)?,
                        foreign_id: string(r, 6)?,
                        ..PartDetail::default()
                    },
                ))
            })?
            .collect()
        })
        .map_err(|e| other("load parts", e))?;
    tx.commit().map_err(|e| other("load session", e))?;

    // A tool result names the tool its call used, first call per id winning.
    let mut tool_names: HashMap<String, String> = HashMap::new();
    for (_, p) in &parts {
        if p.kind == "tool_call" && !p.tool_call_id.is_empty() {
            let name = tool_name_of(&p.data);
            if !name.is_empty() {
                tool_names.entry(p.tool_call_id.clone()).or_insert(name);
            }
        }
    }
    let mut by_message: HashMap<String, Vec<PartDetail>> = HashMap::new();
    for (message_id, mut p) in parts {
        if p.kind == "tool_result" {
            match tool_names
                .get(&p.tool_call_id)
                .filter(|_| !p.tool_call_id.is_empty())
            {
                Some(name) => (p.tool_name, p.linked) = (name.clone(), true),
                None => (p.tool_name, p.linked) = ("unknown tool".into(), false),
            }
        }
        by_message.entry(message_id).or_default().push(p);
    }
    let messages = messages
        .into_iter()
        .map(|(id, mut m)| {
            m.parts = by_message.remove(&id).unwrap_or_default();
            m
        })
        .collect();
    Ok(SessionDetail {
        session,
        turns,
        messages,
    })
}

/// Every session spawned under this one — subagents, and theirs. Their spend is part of what the parent spent.
pub fn descendant_session_ids(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<String>, StoreError> {
    conn.prepare(
        // UNION on the id alone: each session once, and a parent loop in
        // the data ends instead of recursing.
        "WITH RECURSIVE tree(id) AS (SELECT id FROM session WHERE parent_id = ?1 \
         UNION SELECT s.id FROM session s JOIN tree t ON s.parent_id = t.id) \
         SELECT id FROM tree WHERE id != ?1 ORDER BY id",
    )
    .and_then(|mut st| st.query_map([session_id], |r| r.get(0))?.collect())
    .map_err(|e| other("list child sessions", e))
}

/// The `name` a tool call's data carries.
pub fn tool_name_of(data: &str) -> String {
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|v| v.get("name")?.as_str().map(String::from))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Home;
    use crate::*;

    fn thread(foreign: &str, provider: &str) -> Thread {
        Thread {
            worktree: Worktree {
                path: "/repo".into(),
                ..Worktree::default()
            },
            session: Session {
                title: format!("t {foreign}"),
                harness: "claude".into(),
                ..Session::default()
            },
            binding: Binding {
                provider: provider.into(),
                harness: "claude".into(),
                foreign_session_id: foreign.into(),
                ..Binding::default()
            },
            turns: vec![
                Turn {
                    cost_input: 2,
                    ..Turn::default()
                },
                Turn {
                    cost_input: 3,
                    ..Turn::default()
                },
            ],
            messages: vec![Message {
                role: Role::Assistant,
                provider: provider.into(),
                model: "m".into(),
                foreign_id: "x".into(),
                usage: String::new(),
                raw_json: None,
                turn_seq: None,
                parts: vec![
                    Part {
                        kind: "tool_call".into(),
                        tool_call_id: "c1".into(),
                        data: r#"{"name":"Bash"}"#.into(),
                        ..Part::default()
                    },
                    Part {
                        kind: "tool_result".into(),
                        tool_call_id: "c1".into(),
                        ..Part::default()
                    },
                    Part {
                        kind: "tool_result".into(),
                        tool_call_id: "c9".into(),
                        ..Part::default()
                    },
                ],
            }],
            ..Thread::default()
        }
    }

    #[test]
    fn a_session_lists_resolves_and_reads_back_in_full() {
        let home = Home::new("query");
        let env = home.env();
        let conn = open(&env).unwrap();
        Writer::new(&conn)
            .ingest(&thread("s1", "anthropic"))
            .unwrap();
        Writer::new(&conn)
            .ingest(&thread("s2", "anthropic"))
            .unwrap();
        let rows = list_sessions(&conn, "", "", 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].turn_count, rows[0].sum_input), (2, 5));
        assert!(list_sessions(&conn, "cursor", "", 0).unwrap().is_empty());
        assert_eq!(list_sessions(&conn, "", "/repo", 1).unwrap().len(), 1);
        assert!(list_sessions(&conn, "", "", -2).is_err());

        let id = resolve_session_id(&conn, "s1").unwrap();
        assert_eq!(resolve_session_id(&conn, &id).unwrap(), id);
        assert_eq!(
            resolve_session_id(&conn, &id[..id.len() - 1]).unwrap(),
            id,
            "a unique prefix resolves"
        );
        assert!(matches!(
            resolve_session_id(&conn, "short"),
            Err(StoreError::NotFound(_))
        ));
        let d = load_session_detail(&conn, &id).unwrap();
        let parts = &d.messages[0].parts;
        assert_eq!(
            (parts[1].tool_name.as_str(), parts[1].linked),
            ("Bash", true)
        );
        assert_eq!(
            (parts[2].tool_name.as_str(), parts[2].linked),
            ("unknown tool", false)
        );
        assert!(matches!(
            load_session_detail(&conn, "nope"),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn one_foreign_id_under_two_providers_is_ambiguous_by_name() {
        let home = Home::new("ambiguous");
        let env = home.env();
        let conn = open(&env).unwrap();
        Writer::new(&conn)
            .ingest(&thread("same", "anthropic"))
            .unwrap();
        Writer::new(&conn)
            .ingest(&thread("same", "openai"))
            .unwrap();
        match resolve_session_id(&conn, "same") {
            Err(StoreError::Ambiguous { ids, .. }) => assert_eq!(ids.len(), 2),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_turn_is_priced_by_its_own_model_and_synthetic_names_no_model() {
        let home = Home::new("groups");
        let env = home.env();
        let conn = open(&env).unwrap();
        let msg = |model: &str, turn: i64, fid: &str| Message {
            role: Role::Assistant,
            provider: "anthropic".into(),
            model: model.into(),
            foreign_id: fid.into(),
            usage: String::new(),
            raw_json: None,
            turn_seq: Some(turn),
            parts: Vec::new(),
        };
        let th = Thread {
            worktree: Worktree {
                path: "/repo".into(),
                ..Worktree::default()
            },
            session: Session {
                title: "hop".into(),
                harness: "claude".into(),
                provider: "anthropic".into(),
                model: "fable".into(),
                ..Session::default()
            },
            binding: Binding {
                provider: "claude".into(),
                harness: "claude".into(),
                foreign_session_id: "s".into(),
                ..Binding::default()
            },
            turns: vec![
                Turn {
                    cost_input: 1,
                    ..Turn::default()
                },
                Turn {
                    cost_input: 2,
                    ..Turn::default()
                },
                Turn {
                    cost_input: 4,
                    cost_usd_micros: Some(9),
                    ..Turn::default()
                },
            ],
            messages: vec![
                msg("opus", 0, "a"),
                msg("sonnet", 1, "b"),
                msg("<synthetic>", 1, "c"),
            ],
            ..Thread::default()
        };
        Writer::new(&conn).ingest(&th).unwrap();
        let id = resolve_session_id(&conn, "s").unwrap();
        let groups = &cost_groups(&conn, std::slice::from_ref(&id)).unwrap()[&id];
        let got: Vec<(&str, bool, i64, i64)> = groups
            .iter()
            .map(|g| (g.model.as_str(), g.reported, g.input, g.usd_micros))
            .collect();
        assert_eq!(
            got,
            vec![
                ("fable", true, 4, 9),
                ("opus", false, 1, 0),
                ("sonnet", false, 2, 0)
            ],
            "no message: the session's model"
        );
        assert_eq!(
            cost_groups(&conn, &[]).unwrap()[&id],
            *groups,
            "no ids is every session"
        );
        let d = load_session_detail(&conn, &id).unwrap();
        assert_eq!(
            d.turns.iter().map(|t| t.model.as_str()).collect::<Vec<_>>(),
            vec!["opus", "sonnet", "fable"]
        );

        // A store from before the link: a re-import links what it skips.
        conn.execute("UPDATE message SET turn_id = NULL", [])
            .unwrap();
        assert_eq!(
            load_session_detail(&conn, &id).unwrap().turns[0].model,
            "fable"
        );
        Writer::new(&conn).ingest(&th).unwrap();
        assert_eq!(
            load_session_detail(&conn, &id).unwrap().turns[0].model,
            "opus"
        );
    }
}

/// Projects R-PRJ-6 and D21: the worktree's common git directory, the
/// project filter and the ledger's turn times.
#[cfg(test)]
mod project_tests {
    use super::*;
    use crate::testing::Home;
    use crate::*;

    fn message(turn: i64, foreign: &str, raw: Option<&str>) -> Message {
        Message {
            role: Role::Assistant,
            provider: "anthropic".into(),
            model: "claude-x".into(),
            foreign_id: foreign.into(),
            usage: String::new(),
            raw_json: raw.map(str::to_string),
            turn_seq: Some(turn),
            parts: Vec::new(),
        }
    }

    fn thread(path: &str, foreign: &str, messages: Vec<Message>, turns: usize) -> Thread {
        Thread {
            worktree: Worktree {
                path: path.into(),
                vcs: "git".into(),
                name: "w".into(),
            },
            session: Session {
                title: foreign.into(),
                provider: "anthropic".into(),
                model: "claude-x".into(),
                harness: "claude".into(),
                ..Session::default()
            },
            binding: Binding {
                provider: "anthropic".into(),
                harness: "claude".into(),
                foreign_session_id: foreign.into(),
                ..Binding::default()
            },
            turns: (0..turns)
                .map(|_| Turn {
                    status: "done".into(),
                    cost_input: 10,
                    cost_output: 5,
                    ..Turn::default()
                })
                .collect(),
            messages,
            ..Thread::default()
        }
    }

    #[test]
    fn a_worktree_records_its_common_git_directory_and_an_older_file_gains_it_on_open() {
        let home = Home::new("pj06-common");
        let env = home.env();
        let repo = home.0.join("repo");
        std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        std::fs::write(repo.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();
        std::fs::write(repo.join(".git/config"), "[core]\n").unwrap();
        let wt = home.0.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        let conn = open(&env).unwrap();
        Writer::new(&conn)
            .ingest(&thread(&repo.display().to_string(), "a", Vec::new(), 1))
            .unwrap();
        Writer::new(&conn)
            .ingest(&thread(&wt.display().to_string(), "b", Vec::new(), 1))
            .unwrap();
        Writer::new(&conn)
            .ingest(&thread("cursor:slug", "c", Vec::new(), 1))
            .unwrap();
        let rows = worktrees(&conn).unwrap();
        let common = |p: &std::path::Path| {
            rows.iter()
                .find(|r| r.path == p.display().to_string())
                .unwrap()
                .common_dir
                .clone()
        };
        let want = repo.join(".git").canonicalize().unwrap();
        assert_eq!(
            std::path::PathBuf::from(common(&repo))
                .canonicalize()
                .unwrap(),
            want
        );
        assert_eq!(
            common(&wt),
            want.display().to_string(),
            "a linked worktree records its repository's common directory, canonical"
        );
        // Removed as `git worktree remove` removes it: what was recorded
        // still names the repository.
        std::fs::remove_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        std::fs::remove_dir_all(&wt).unwrap();
        assert!(
            std::path::Path::new(&common(&wt)).is_dir(),
            "still names the repository's common directory"
        );
        assert_eq!(
            rows.iter()
                .find(|r| r.path == "cursor:slug")
                .unwrap()
                .common_dir,
            "",
            "no directory on disk, none recorded"
        );

        // The project filter: by worktree ids.
        let ids: Vec<String> = rows
            .iter()
            .filter(|r| !r.common_dir.is_empty())
            .map(|r| r.id.clone())
            .collect();
        let mut listed: Vec<String> = list_sessions_in(&conn, "", "", Some(&ids), -1)
            .unwrap()
            .into_iter()
            .map(|s| s.title)
            .collect();
        listed.sort();
        assert_eq!(listed, ["a", "b"]);
        assert_eq!(
            list_sessions_in(&conn, "", "", Some(&[]), -1)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(list_sessions(&conn, "", "", -1).unwrap().len(), 3);

        // A file from before the column: rebuilt by hand without it, as a
        // build before this one left it, then opened.
        conn.execute_batch("ALTER TABLE worktree DROP COLUMN common_dir; DROP INDEX idx_turn_updated; DROP INDEX idx_message_turn_seq").unwrap();
        drop(conn);
        let conn = open(&env).unwrap();
        let rows = worktrees(&conn).unwrap();
        let after = |p: &std::path::Path| {
            rows.iter()
                .find(|r| r.path == p.display().to_string())
                .unwrap()
                .common_dir
                .clone()
        };
        assert_eq!(
            after(&repo),
            want.display().to_string(),
            "filled from its path on open"
        );
        assert_eq!(
            after(&wt),
            "",
            "a worktree gone before the upgrade has nothing to read it from"
        );
        let indexes: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(
            ["idx_turn_updated", "idx_message_turn_seq"]
                .iter()
                .all(|i| indexes.iter().any(|x| x == i)),
            "the ledger's indexes come with the column: {indexes:?}"
        );
        drop(conn);
        drop(open(&env).unwrap());
        assert_eq!(check(&env).status, "pass");
    }

    #[test]
    fn a_turn_runs_when_its_messages_say_not_when_it_was_stored() {
        let home = Home::new("pj06-times");
        let conn = open(&home.env()).unwrap();
        let claude = |t: &str| format!(r#"{{"type":"assistant","timestamp":"{t}"}}"#);
        let messages = vec![
            message(0, "c1", Some(&claude("2026-12-11T23:50:00.000Z"))),
            message(0, "c2", Some(&claude("2026-12-11T23:58:30Z"))),
            // Its last line carries no time: the last one that does ends it.
            message(0, "c2b", Some(r#"{"type":"summary"}"#)),
            message(1, "c3", Some(&claude("2026-12-12T00:10:00.250Z"))),
            message(2, "c4", Some(r#"{"time":{"created":1765500000000}}"#)),
            // A native log event's id: UUIDv7, its first 48 bits the time.
            message(3, "019b1234-5678-7abc-8def-0123456789ab", None),
            message(4, "not json", Some("{broken")),
        ];
        Writer::new(&conn)
            .ingest(&thread("/nowhere", "s", messages, 6))
            .unwrap();
        let turns = ledger_turns(&conn, 0).unwrap();
        assert_eq!(turns.len(), 6);
        let day1 = 1_797_033_000_000; // 2026-12-11T23:50:00Z
        assert_eq!(
            (turns[0].started_ms, turns[0].ended_ms),
            (day1, day1 + 8 * 60_000 + 30_000)
        );
        assert_eq!(turns[1].started_ms, day1 + 20 * 60_000 + 250);
        assert_eq!(turns[2].started_ms, 1_765_500_000_000);
        assert_eq!(turns[3].started_ms, 0x019b_1234_5678);
        assert!(
            turns[4].started_ms > 1_700_000_000_000 && turns[5].started_ms == turns[4].started_ms,
            "no time of its own: when it was stored"
        );
        assert_eq!(
            (
                turns[0].provider.as_str(),
                turns[0].model.as_str(),
                turns[0].input,
                turns[0].output
            ),
            ("anthropic", "claude-x", 10, 5)
        );
        assert!(ledger_turns(&conn, now_ms() + 60_000).unwrap().is_empty());
    }
}
