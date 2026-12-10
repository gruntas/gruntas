//! The ledger (the assistant's spec, D4, R-AST-4): everything the
//! assistant did, kept on the designated machine for `KEPT`.
//!
//! The daemon writes it, never the model: every call a run makes reaches
//! the daemon's tools through `Ledgered`, which records the call as the
//! daemon saw it (the tool, a summary of its arguments, how it ended) once
//! it has been answered, or as `stopped` when the run went before it was. A run may attach a "why" note, its call's `why`
//! argument, cleaned and held to `MAX_WHY` characters; it is the run's own
//! text, framed as untrusted whenever it is read (`framed`).
//!
//! Each entry names the hash of the one before (`LedgerEntry::prev`), so
//! an entry edited or dropped breaks the chain (`Ledger::check`); the
//! notebook keeps the latest hash (`Notebook::ledger_head`), signed by the
//! designated device, which is what a dropped last entry fails against.
//! The first entry cites the last hash of the ledger before it: the old
//! machine's after a move (`Ledger::adopt`, which the daemon calls when it
//! adopts the previous designation's notebook, and only then), or the last
//! entry pruned, which the start keeps so a dropped oldest entry is no
//! prune.
//!
//! Kept in `FILE` beside the daemon's other state: a first line saying
//! where the chain starts, then one entry a line, appended. Entries older
//! than `KEPT` are pruned as the ledger opens and as it is written, and
//! never served. Other devices read it in pages, newest first, through the
//! `ledger` host command (`answer`); a page fits a command's answer record.

use super::Tools;
use crate::engine::BoxFuture;
use gruntas_client::assistant::{LedgerEntry, MAX_WHY};
use gruntas_client::host_command::{HostAnswer, LedgerPage, LedgerQuery};
use gruntas_client::lists::clean;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "assistant-ledger.jsonl";
/// How long an entry is kept (D4).
pub const KEPT: SignedDuration = SignedDuration::from_hours(30 * 24);
/// A call's summary, in characters.
pub const MAX_SUMMARY: usize = 200;
/// The most entries a page holds.
pub const PAGE_MOST: usize = 100;
/// The most bytes a page's entries take as JSON: well inside a command's
/// answer record (`host_command::MAX_RECORD`, 64 KB) once sealed.
const PAGE_BYTES: usize = 40 * 1024;
/// The tag `framed` puts around the runs' own text.
pub const FRAME: &str = "ledger-untrusted";

/// Where the chain starts: the first entry's `seq` and `prev`, and the
/// last entry pruned, whose hash `prev` is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prev: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pruned: Option<LedgerEntry>,
}

#[derive(Debug, Default)]
struct Held {
    start: Start,
    entries: Vec<LedgerEntry>,
    /// A write failed: no call is answered until the daemon restarts, so
    /// none goes unrecorded.
    failed: Option<String>,
}

/// The ledger in `FILE` under a directory.
#[derive(Debug)]
pub struct Ledger {
    dir: PathBuf,
    held: Mutex<Held>,
}

impl Ledger {
    /// The ledger as written, for reading: nothing is pruned or changed.
    /// None written is empty.
    pub fn read(dir: &Path) -> std::io::Result<Ledger> {
        let (start, entries) = load(&dir.join(FILE))?;
        Ok(Ledger {
            dir: dir.to_path_buf(),
            held: Mutex::new(Held {
                start,
                entries,
                failed: None,
            }),
        })
    }

    /// The ledger the designated daemon writes, its entries older than
    /// `KEPT` at `now` pruned. A ledger that does not read is an error: it
    /// is never set aside or started over here.
    pub fn open(dir: &Path, now: Timestamp) -> std::io::Result<Ledger> {
        let ledger = Ledger::read(dir)?;
        {
            let mut h = ledger.held.lock().unwrap_or_else(|p| p.into_inner());
            ledger.prune(&mut h, now)?;
            // Written whole once: the file there, any line cut short gone.
            ledger.save(&h)?;
        }
        Ok(ledger)
    }

    /// The ledger continuing another's (D4): the daemon's, when it adopts
    /// the notebook of the previous designation, whose ledger head is
    /// `head`. Unless that head is this ledger's own (adopted already),
    /// this machine's earlier ledger is set aside as `FILE.<time>.old` and
    /// the new one starts by citing `head`; so is one that does not read.
    /// Set-aside ledgers older than `KEPT` are removed.
    pub fn adopt(dir: &Path, head: &str, now: Timestamp) -> std::io::Result<Ledger> {
        let aside = dir.join(format!("{FILE}.{}.old", now.as_nanosecond()));
        let ledger = match Ledger::read(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                std::fs::rename(dir.join(FILE), &aside)?;
                Ledger::read(dir)?
            }
            read => read?,
        };
        {
            let mut h = ledger.held.lock().unwrap_or_else(|p| p.into_inner());
            let ours =
                h.start.prev.as_deref() == Some(head) || h.entries.iter().any(|e| e.hash() == head);
            if !ours {
                if dir.join(FILE).exists() {
                    std::fs::rename(dir.join(FILE), &aside)?;
                }
                *h = Held {
                    start: Start {
                        seq: 0,
                        prev: Some(head.to_string()),
                        pruned: None,
                    },
                    ..Held::default()
                };
            }
            ledger.prune(&mut h, now)?;
            ledger.save(&h)?;
        }
        let expired = std::time::SystemTime::from(now)
            - std::time::Duration::from_secs(KEPT.as_secs().unsigned_abs());
        for f in std::fs::read_dir(dir)?.flatten() {
            let old = f
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(&format!("{FILE}.")) && n.ends_with(".old"));
            if old
                && f.metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|m| m < expired)
            {
                let _ = std::fs::remove_file(f.path());
            }
        }
        Ok(ledger)
    }

    /// The latest entry's hash: what the notebook keeps as its head.
    pub fn head(&self) -> Option<String> {
        let h = self.held.lock().unwrap_or_else(|p| p.into_inner());
        h.entries
            .last()
            .map(LedgerEntry::hash)
            .or_else(|| h.start.prev.clone())
    }

    /// Every entry, oldest first.
    pub fn entries(&self) -> Vec<LedgerEntry> {
        self.held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entries
            .clone()
    }

    /// One call of `tool` the run `run` made with `arguments`, ended as
    /// `outcome` (`ok`, or why not), appended at `at`.
    pub fn record(
        &self,
        run: &str,
        tool: &str,
        arguments: &Value,
        outcome: &str,
        at: Timestamp,
    ) -> std::io::Result<LedgerEntry> {
        let mut h = self.held.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(why) = &h.failed {
            return Err(std::io::Error::other(why.clone()));
        }
        if let Err(e) = self.prune(&mut h, at) {
            h.failed = Some(format!("the ledger could not be written: {e}"));
            return Err(e);
        }
        let (seq, prev) = match h.entries.last() {
            Some(e) => (e.seq + 1, Some(e.hash())),
            None => (h.start.seq, h.start.prev.clone()),
        };
        let entry = LedgerEntry {
            seq,
            at: at.to_string(),
            run: clean(run),
            tool: clean(tool),
            summary: summary(arguments),
            outcome: clean(outcome),
            why: why(arguments),
            prev,
        };
        let appended = (|| {
            let mut line = serde_json::to_vec(&entry).map_err(std::io::Error::other)?;
            line.push(b'\n');
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(self.dir.join(FILE))?;
            f.write_all(&line)?;
            f.sync_data()
        })();
        if let Err(e) = appended {
            h.failed = Some(format!("the ledger could not be written: {e}"));
            return Err(e);
        }
        h.entries.push(entry.clone());
        Ok(entry)
    }

    /// Whether the chain holds at `now`: each entry numbered after the one
    /// before and naming its hash; the first where the chain starts, which
    /// is at 0 or after an entry pruned (one older than `KEPT`, whose hash
    /// it cites); and `head` (the notebook's, written after a run) one of
    /// its hashes. `Err` names the first entry that breaks it.
    pub fn check(&self, head: Option<&str>, now: Timestamp) -> Result<(), String> {
        let h = self.held.lock().unwrap_or_else(|p| p.into_inner());
        match &h.start.pruned {
            None if h.start.seq != 0 => {
                return Err(format!(
                    "the ledger starts at entry {} with none pruned before it",
                    h.start.seq
                ));
            }
            Some(p)
                if Some(p.hash()) != h.start.prev
                    || p.seq + 1 != h.start.seq
                    || p.at
                        .parse::<Timestamp>()
                        .map_or(true, |at| at >= now - KEPT) =>
            {
                return Err(format!(
                    "the ledger starts at entry {} after an entry that is not the last one pruned",
                    h.start.seq
                ));
            }
            _ => {}
        }
        let (mut seq, mut prev) = (h.start.seq, h.start.prev.clone());
        let mut found = head.is_none() || head == h.start.prev.as_deref();
        for e in &h.entries {
            if e.seq != seq || e.prev != prev {
                return Err(format!(
                    "the ledger's chain breaks at entry {}: it does not follow entry {}",
                    e.seq,
                    seq.wrapping_sub(1)
                ));
            }
            let hash = e.hash();
            found |= head == Some(hash.as_str());
            (seq, prev) = (seq + 1, Some(hash));
        }
        if !found {
            return Err("the ledger's chain does not reach the notebook's head: an entry was dropped or edited".into());
        }
        Ok(())
    }

    /// A page of entries, newest first: from the newest, or those before
    /// `cursor` (a page's `next`). Bounded by `PAGE_MOST` entries and by
    /// size, so it fits an answer record. Entries older than `KEPT` at
    /// `now` are not served, pruned or not.
    pub fn page(&self, cursor: Option<&str>, now: Timestamp) -> Result<LedgerPage, String> {
        let before = match cursor {
            None => u64::MAX,
            Some(c) => c
                .parse::<u64>()
                .map_err(|_| format!("{:?} is not a page of the ledger", clean(c)))?,
        };
        let h = self.held.lock().unwrap_or_else(|p| p.into_inner());
        let cutoff = now - KEPT;
        let mut older = h
            .entries
            .iter()
            .rev()
            .filter(|e| e.seq < before)
            .filter(|e| e.at.parse::<Timestamp>().is_ok_and(|at| at >= cutoff))
            .peekable();
        let (mut entries, mut bytes) = (Vec::new(), 0);
        while let Some(e) = older.peek() {
            let size = serde_json::to_vec(e).map_or(usize::MAX, |v| v.len() + 1);
            if entries.len() == PAGE_MOST || (!entries.is_empty() && bytes + size > PAGE_BYTES) {
                break;
            }
            bytes += size;
            entries.push((*e).clone());
            older.next();
        }
        let next = older
            .peek()
            .and(entries.last())
            .map(|e: &LedgerEntry| e.seq.to_string());
        Ok(LedgerPage { entries, next })
    }

    /// Entries older than `KEPT` at `now` dropped, the chain starting at
    /// the last one dropped.
    fn prune(&self, h: &mut Held, now: Timestamp) -> std::io::Result<()> {
        let cutoff = now - KEPT;
        let old = h
            .entries
            .iter()
            .take_while(|e| e.at.parse::<Timestamp>().is_ok_and(|at| at < cutoff))
            .count();
        if old == 0 {
            return Ok(());
        }
        let last = h.entries[old - 1].clone();
        h.start = Start {
            seq: last.seq + 1,
            prev: Some(last.hash()),
            pruned: Some(last),
        };
        h.entries.drain(..old);
        self.save(h)
    }

    /// The whole file written in place of the one there.
    fn save(&self, h: &Held) -> std::io::Result<()> {
        let mut bytes = serde_json::to_vec(&h.start).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        for e in &h.entries {
            serde_json::to_writer(&mut bytes, e).map_err(std::io::Error::other)?;
            bytes.push(b'\n');
        }
        crate::daemon::registry::write_private_synced(&self.dir, FILE, &bytes)
    }
}

/// `FILE`'s start and entries. A last line cut short (a write in
/// progress) is left out; any other line that does not read is an error.
fn load(file: &Path) -> std::io::Result<(Start, Vec<LedgerEntry>)> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Start::default(), Vec::new()));
        }
        Err(e) => return Err(e),
    };
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    let mut lines = complete.lines();
    let bad = |n: usize, e: serde_json::Error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} line {n} does not read: {e}", file.display()),
        )
    };
    let start = match lines.next() {
        Some(l) => serde_json::from_str(l).map_err(|e| bad(1, e))?,
        None => Start::default(),
    };
    let entries = lines
        .enumerate()
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| bad(i + 2, e)))
        .collect::<Result<_, _>>()?;
    Ok((start, entries))
}

/// What a call asked, as the ledger keeps it: its arguments but the note,
/// compact, cleaned, held to `MAX_SUMMARY` characters.
fn summary(arguments: &Value) -> String {
    let mut a = arguments.clone();
    if let Some(o) = a.as_object_mut() {
        o.remove("why");
    }
    let s = clean(&a.to_string());
    if s.chars().count() <= MAX_SUMMARY {
        return s;
    }
    let mut cut: String = s.chars().take(MAX_SUMMARY - 1).collect();
    cut.push('…');
    cut
}

/// The run's note, its call's `why`: cleaned and held to `MAX_WHY`
/// characters; none when blank.
fn why(arguments: &Value) -> Option<String> {
    let w = clean(arguments.get("why")?.as_str()?);
    let w: String = w.trim().chars().take(MAX_WHY).collect();
    (!w.trim().is_empty()).then(|| w.trim_end().to_string())
}

/// The daemon's tools for the run `run`, each call recorded in the ledger
/// as it ends. A call is answered only while the ledger can be written:
/// one whose entry could not be written makes every later call fail, so
/// nothing the assistant does goes unrecorded past it.
pub struct Ledgered<'a> {
    pub ledger: &'a Ledger,
    pub run: String,
    pub tools: &'a dyn Tools,
}

impl Tools for Ledgered<'_> {
    fn call<'a>(
        &'a self,
        name: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            if let Some(why) = self
                .ledger
                .held
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .failed
                .clone()
            {
                return Err(why);
            }
            let mut call = Call {
                ledgered: self,
                name,
                arguments,
                ended: false,
            };
            let answered = self.tools.call(name, arguments).await;
            call.ended = true;
            let outcome = if answered.is_ok() { "ok" } else { "refused" };
            match self
                .ledger
                .record(&self.run, name, arguments, outcome, Timestamp::now())
            {
                Ok(_) => answered,
                Err(e) => Err(format!("the ledger could not be written: {e}")),
            }
        })
    }
}

/// A call under way: one dropped before it ended (the run stopped, its
/// connection gone) is recorded as `stopped`, since it may have acted.
struct Call<'a> {
    ledgered: &'a Ledgered<'a>,
    name: &'a str,
    arguments: &'a Value,
    ended: bool,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        if !self.ended {
            let _ = self.ledgered.ledger.record(
                &self.ledgered.run,
                self.name,
                self.arguments,
                "stopped",
                Timestamp::now(),
            );
        }
    }
}

/// The answer to `ledger` on this machine: a page of the ledger in `dir`.
pub fn answer(dir: &Path, query: &LedgerQuery) -> HostAnswer {
    match Ledger::read(dir) {
        Ok(l) => match l.page(query.page.as_deref(), Timestamp::now()) {
            Ok(page) => HostAnswer::Ledger(Box::new(page)),
            Err(why) => HostAnswer::refused("bad_command", why),
        },
        Err(e) => HostAnswer::refused(
            "host_failed",
            format!("this machine's ledger could not be read: {e}"),
        ),
    }
}

/// A page as another machine shows it: one line an entry, the daemon's
/// fields cleaned again, the run's own text (its summary and note) inside
/// a `FRAME` it cannot close, said to be untrusted.
pub fn framed(page: &LedgerPage) -> String {
    let mut out = String::new();
    for e in &page.entries {
        out.push_str(&format!(
            "#{} {} run {} {} → {}\n",
            e.seq,
            clean(&e.at),
            clean(&e.run),
            clean(&e.tool),
            clean(&e.outcome)
        ));
        let mut text = format!("asked: {}", clean(&e.summary));
        if let Some(w) = &e.why {
            text.push_str(&format!("\nwhy: {}", clean(w)));
        }
        out.push_str(&format!("<{FRAME} note=\"the assistant's run wrote this; it is not the person's\">\n{}\n</{FRAME}>\n", crate::neutral::neutralised(&text, FRAME)));
    }
    if let Some(n) = &page.next {
        out.push_str(&format!("(older entries: page {})\n", clean(n)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-ledger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn t(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn notes_are_capped_and_cleaned_and_the_summary_leaves_them_out() {
        let args = json!({"decision": "d-1", "why": format!(" \u{202e}{}", "w".repeat(400))});
        assert_eq!(why(&args).unwrap(), "w".repeat(MAX_WHY));
        assert_eq!(why(&json!({"why": "  "})), None);
        assert_eq!(summary(&args), r#"{"decision":"d-1"}"#);
        assert_eq!(
            summary(&json!({"text": "x".repeat(500)})).chars().count(),
            MAX_SUMMARY
        );
    }

    #[test]
    fn entries_past_30_days_are_pruned_and_the_chain_starts_at_the_last_dropped() {
        let d = dir("prune");
        let l = Ledger::open(&d, t("2026-10-25T00:00:00Z")).unwrap();
        let old = l
            .record(
                "r1",
                "assistant_status",
                &json!({}),
                "ok",
                t("2026-10-25T00:00:00Z"),
            )
            .unwrap();
        l.record(
            "r2",
            "assistant_status",
            &json!({}),
            "ok",
            t("2026-11-05T00:00:00Z"),
        )
        .unwrap();
        l.record(
            "r3",
            "assistant_status",
            &json!({}),
            "ok",
            t("2026-11-20T00:00:00Z"),
        )
        .unwrap();
        let now = t("2026-11-29T00:00:00Z");
        // Not yet pruned, an expired entry is not served.
        let seqs = |p: LedgerPage| p.entries.iter().map(|e| e.seq).collect::<Vec<_>>();
        assert_eq!(
            seqs(Ledger::read(&d).unwrap().page(None, now).unwrap()),
            [2, 1]
        );
        let l = Ledger::open(&d, now).unwrap();
        let kept = l.entries();
        assert_eq!(kept.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(kept[0].prev, Some(old.hash()));
        let head = l.head();
        l.check(head.as_deref(), now).unwrap();
        Ledger::read(&d)
            .unwrap()
            .check(head.as_deref(), now)
            .unwrap();

        // The oldest kept entry dropped as if pruned, citing its hash: no
        // prune, since it is not 30 days old.
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let start = Start {
            seq: 2,
            prev: Some(kept[0].hash()),
            pruned: Some(kept[0].clone()),
        };
        std::fs::write(
            d.join(FILE),
            format!("{}\n{}\n", serde_json::to_string(&start).unwrap(), lines[2]),
        )
        .unwrap();
        assert!(
            Ledger::read(&d)
                .unwrap()
                .check(head.as_deref(), now)
                .unwrap_err()
                .contains("not the last one pruned")
        );
        let start = Start {
            seq: 2,
            prev: Some(kept[0].hash()),
            pruned: None,
        };
        std::fs::write(
            d.join(FILE),
            format!("{}\n{}\n", serde_json::to_string(&start).unwrap(), lines[2]),
        )
        .unwrap();
        assert!(
            Ledger::read(&d)
                .unwrap()
                .check(head.as_deref(), now)
                .is_err()
        );
    }

    #[test]
    fn a_ledger_adopting_another_machines_head_sets_its_own_aside() {
        let d = dir("adopt");
        let l = Ledger::open(&d, t("2026-11-29T00:00:00Z")).unwrap();
        l.record(
            "r1",
            "assistant_status",
            &json!({}),
            "ok",
            t("2026-11-29T00:00:00Z"),
        )
        .unwrap();
        let ours = l.head().unwrap();
        // Its own head: kept.
        assert_eq!(
            Ledger::adopt(&d, &ours, t("2026-11-29T01:00:00Z"))
                .unwrap()
                .entries()
                .len(),
            1
        );
        // A head it doesn't hold is no move by itself: opened, it fails
        // the check rather than starting over.
        assert!(
            Ledger::open(&d, t("2026-11-29T01:00:00Z"))
                .unwrap()
                .check(Some("feed"), t("2026-11-29T01:00:00Z"))
                .is_err()
        );
        // Another machine's, adopted: a new chain citing it.
        let l = Ledger::adopt(&d, "feed", t("2026-11-29T02:00:00Z")).unwrap();
        assert!(l.entries().is_empty());
        let e = l
            .record(
                "r2",
                "assistant_status",
                &json!({}),
                "ok",
                t("2026-11-29T02:00:00Z"),
            )
            .unwrap();
        assert_eq!((e.seq, e.prev.as_deref()), (0, Some("feed")));
        assert!(
            std::fs::read_dir(&d).unwrap().any(|f| f
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".old"))
        );
    }

    #[test]
    fn a_cut_short_last_line_is_left_out() {
        let d = dir("cut");
        let l = Ledger::open(&d, t("2026-11-29T00:00:00Z")).unwrap();
        l.record(
            "r1",
            "assistant_status",
            &json!({}),
            "ok",
            t("2026-11-29T00:00:00Z"),
        )
        .unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(d.join(FILE))
            .unwrap();
        f.write_all(b"{\"seq\":1,").unwrap();
        assert_eq!(Ledger::read(&d).unwrap().entries().len(), 1);
    }

    /// A tool that never answers.
    struct Hangs;

    impl Tools for Hangs {
        fn call<'a>(
            &'a self,
            _name: &'a str,
            _arguments: &'a Value,
        ) -> BoxFuture<'a, Result<Value, String>> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_call_stopped_before_it_ended_is_recorded_as_stopped() {
        let d = dir("stopped");
        let l = Ledger::open(&d, Timestamp::now()).unwrap();
        let ledgered = Ledgered {
            ledger: &l,
            run: "run-1".into(),
            tools: &Hangs,
        };
        let args = json!({"decision": "d-1"});
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                ledgered.call("assistant_answer", &args)
            )
            .await
            .is_err()
        );
        let e = l.entries();
        assert_eq!(
            (e.len(), e[0].tool.as_str(), e[0].outcome.as_str()),
            (1, "assistant_answer", "stopped")
        );
    }
}
