//! What teammates spent on a shared machine's keys (the clusters spec,
//! R-CLU-24, D26). The owner lends a shareable instance and pays its bill,
//! so the machine keeps, per teammate and per instance, the tokens and the
//! priced cost of their sessions — who and how much, never what.
//!
//! The record is a ledger in the gruntas home, `teammates/spend.jsonl`: one
//! line per teammate turn, appended when the turn's spend is known (the
//! budget's metering, `budget::Spend`, already prices every turn). A line
//! holds counts, a price and the names it is grouped by, and no field a
//! session's content could reach. A ledger rather than a sum read from the
//! sessions' logs, so the bill outlives a session deleted on the machine,
//! and a spend cap — the follow-up D26 names — reads totals without opening
//! a log.
//!
//! `totals` groups it into one row per teammate and instance: what the
//! owner's `gruntas budget` shows, and what the announcement publishes
//! (`presence::Teammates::spend`) for the owner's `gruntas machines` and the
//! dashboard's cluster page. `seen_by` is the one door a reader goes
//! through: the owner sees every row, a teammate only their own.

use crate::budget::Spend;
use crate::log::private_dir;
use gruntas_client::presence::TeammateSpend;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The ledger, under the gruntas home.
pub fn ledger(home: &Path) -> PathBuf {
    home.join("teammates").join("spend.jsonl")
}

/// One teammate turn's spend: whose, on which instance, in which session,
/// and how much. Nothing else: a turn's prompt, output or tool calls never
/// enter it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub time_ms: i64,
    /// The teammate: their device list's root, in hex.
    pub teammate: String,
    /// What the people list calls them, as it did then.
    pub name: String,
    /// The shareable instance the turn ran on.
    pub instance: String,
    /// The session, by id: what tells two sessions apart in `totals`.
    pub session: String,
    pub input: i64,
    pub output: i64,
    pub reasoning: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    /// The priced part, in USD.
    pub usd: f64,
    /// `provider/model` of every call with no price.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpriced: Vec<String>,
}

impl Turn {
    /// A turn of `teammate`'s session on `instance`, from what the budget
    /// metered of it.
    pub fn of(teammate: &str, name: &str, instance: &str, session: &str, spend: &Spend) -> Turn {
        let u = &spend.usage;
        Turn {
            time_ms: gruntas_store::now_ms(),
            teammate: teammate.into(),
            name: name.into(),
            instance: instance.into(),
            session: session.into(),
            input: u.input_tokens.max(0),
            output: u.output_tokens.max(0),
            reasoning: u.reasoning_tokens.max(0),
            cache_read: u.cache_read_tokens.max(0),
            cache_write: u.cache_write_tokens.max(0),
            usd: spend.known_usd,
            unpriced: spend.unpriced.iter().cloned().collect(),
        }
    }
}

/// Appends one turn to the ledger, made private to this user.
pub fn record(home: &Path, turn: &Turn) -> std::io::Result<()> {
    let path = ledger(home);
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let mut o = std::fs::OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut line = serde_json::to_vec(turn).map_err(std::io::Error::other)?;
    line.push(b'\n');
    o.open(&path)?.write_all(&line)
}

/// Every turn the ledger holds; none when there is no ledger. A line that
/// does not read (one cut short by a crash) is skipped, not fatal.
pub fn read(home: &Path) -> std::io::Result<Vec<Turn>> {
    match std::fs::read_to_string(ledger(home)) {
        Ok(s) => Ok(s
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Who is reading the spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader<'a> {
    /// The machine's owner: every teammate's rows.
    Owner,
    /// A teammate, by device list root in hex: their own rows only.
    Teammate(&'a str),
}

/// The turns `reader` may see.
pub fn seen_by<'a>(turns: &'a [Turn], reader: Reader<'_>) -> impl Iterator<Item = &'a Turn> + 'a {
    let only = match reader {
        Reader::Owner => None,
        Reader::Teammate(root) => Some(root.to_string()),
    };
    turns
        .iter()
        .filter(move |t| only.as_deref().is_none_or(|r| r == t.teammate))
}

/// One row per teammate and instance, by name then instance. The name is
/// the latest the ledger holds for that teammate.
pub fn totals<'a>(turns: impl IntoIterator<Item = &'a Turn>) -> Vec<TeammateSpend> {
    let mut rows: BTreeMap<(String, String), (TeammateSpend, BTreeSet<String>)> = BTreeMap::new();
    for t in turns {
        let (row, sessions) = rows
            .entry((t.teammate.clone(), t.instance.clone()))
            .or_insert_with(|| {
                (
                    TeammateSpend {
                        teammate: t.teammate.clone(),
                        instance: t.instance.clone(),
                        ..TeammateSpend::default()
                    },
                    BTreeSet::new(),
                )
            });
        row.name = t.name.clone();
        row.tokens += t.input + t.output + t.reasoning + t.cache_read + t.cache_write;
        row.generated += t.output + t.reasoning;
        row.usd += t.usd;
        row.unpriced |= !t.unpriced.is_empty();
        sessions.insert(t.session.clone());
    }
    let mut out: Vec<TeammateSpend> = rows
        .into_values()
        .map(|(mut row, sessions)| {
            row.sessions = u32::try_from(sessions.len()).unwrap_or(u32::MAX);
            row
        })
        .collect();
    out.sort_by(|a, b| {
        (&a.name, &a.instance, &a.teammate).cmp(&(&b.name, &b.instance, &b.teammate))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Usage;

    fn home(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-spend-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn spend(input: i64, output: i64, usd: f64) -> Spend {
        Spend {
            usage: Usage {
                input_tokens: input,
                output_tokens: output,
                ..Usage::default()
            },
            known_usd: usd,
            unpriced: Default::default(),
        }
    }

    #[test]
    fn turns_group_into_one_row_per_teammate_and_instance_with_their_sessions_counted() {
        let home = home("group");
        for t in [
            Turn::of("aa", "Dana", "work-api", "s1", &spend(1000, 200, 0.25)),
            Turn::of("aa", "Dana", "work-api", "s1", &spend(500, 100, 0.10)),
            Turn::of("aa", "Dana", "work-api", "s2", &spend(10, 5, 0.01)),
            Turn::of("bb", "Lee", "work-api", "s3", &spend(300, 30, 0.05)),
            Turn::of("bb", "Lee", "gateway", "s4", &spend(1, 1, 0.0)),
        ] {
            record(&home, &t).unwrap();
        }
        let turns = read(&home).unwrap();
        let rows = totals(seen_by(&turns, Reader::Owner));
        let got: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    r.instance.as_str(),
                    r.sessions,
                    r.tokens,
                    r.generated,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("Dana", "work-api", 2, 1815, 305),
                ("Lee", "gateway", 1, 2, 1),
                ("Lee", "work-api", 1, 330, 30)
            ]
        );
        assert!((rows[0].usd - 0.36).abs() < 1e-9);
    }

    #[test]
    fn a_teammate_sees_only_their_own_rows() {
        let turns = [
            Turn::of("aa", "Dana", "work-api", "s1", &spend(1, 1, 0.1)),
            Turn::of("bb", "Lee", "work-api", "s2", &spend(2, 2, 0.2)),
        ];
        let rows = totals(seen_by(&turns, Reader::Teammate("bb")));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Lee");
    }

    #[test]
    fn an_unpriced_call_marks_the_row_and_no_ledger_reads_as_none() {
        let home = home("unpriced");
        assert!(read(&home).unwrap().is_empty());
        let mut s = spend(1, 1, 0.0);
        s.unpriced.insert("acme/mystery".into());
        let turns = [Turn::of("aa", "Dana", "gw", "s1", &s)];
        assert!(totals(&turns)[0].unpriced);
    }

    #[test]
    #[cfg(unix)]
    fn the_ledger_is_private_to_this_user() {
        use std::os::unix::fs::PermissionsExt;
        let home = home("private");
        record(
            &home,
            &Turn::of("aa", "Dana", "gw", "s1", &spend(1, 1, 0.0)),
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(ledger(&home))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
