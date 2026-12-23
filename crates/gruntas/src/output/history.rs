//! A chain's ledger, read off the registry's export (R-REV-6) for a person
//! or an agent: one row per revision. What it shows is what the registry
//! said; `gruntas verify` is what checks it. Every word that came from the
//! registry, a note above all, is folded to one terminal-safe row.

use crate::termclean::cell;
use serde_json::Value;

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// The first 8 hex digits of an entry's hash, the way a short commit is.
fn short(hash: &str) -> String {
    hash.chars()
        .filter(char::is_ascii_hexdigit)
        .take(8)
        .collect()
}

/// `2026-12-11 09:41Z`, from Unix seconds; `-` when there are none.
fn when(secs: Option<i64>) -> String {
    secs.and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(
            || "-".into(),
            |t| t.to_string()[..16].replace('T', " ") + "Z",
        )
}

/// `agent / model` from the production record, as far as it names them.
fn who(r: &Value) -> String {
    let record = &r["metadata"]["record"];
    let named: Vec<&str> = ["agent", "model"]
        .iter()
        .map(|k| text(record, k))
        .filter(|s| !s.is_empty())
        .collect();
    if named.is_empty() {
        "-".into()
    } else {
        cell(&named.join("/"))
    }
}

/// One row per revision, behind a heading line.
pub fn lines(export: &Value) -> Vec<String> {
    let revisions = export["revisions"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let deleted = revisions
        .iter()
        .filter(|r| !r["deleted_at"].is_null())
        .count();
    let mut out = vec![format!(
        "{} · {} · {} revision{}{}",
        cell(text(export, "chain")),
        cell(text(export, "visibility")),
        revisions.len(),
        if revisions.len() == 1 { "" } else { "s" },
        if deleted > 0 {
            format!(" ({deleted} deleted)")
        } else {
            String::new()
        }
    )];
    for r in revisions {
        let n = r["n"].as_u64().unwrap_or_default();
        let at = when(r["created_at"].as_i64());
        let hash = short(text(r, "hash"));
        if r["deleted_at"].is_null() {
            out.push(format!(
                "v{n}  {hash}  {at}  live     {}  \"{}\"",
                who(r),
                cell(text(r, "note"))
            ));
        } else {
            out.push(format!(
                "v{n}  {hash}  {at}  deleted  {}",
                cell(text(r, "deleted_at"))
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_show_the_note_who_and_when_and_a_tombstone_shows_only_what_remains() {
        let export = json!({"chain": "chn_1", "visibility": "public", "revisions": [
            {"n": 1, "hash": "9e69f4c1aabb", "created_at": 1_790_000_060, "deleted_at": null, "note": "Fix\u{1b}[31m legend\ncolours",
             "metadata": {"record": {"agent": "claude-code", "model": "opus"}}},
            {"n": 2, "hash": "00112233ffff", "created_at": 1_790_000_120, "deleted_at": "2026-12-11T09:00:00Z"}
        ]});
        let l = lines(&export);
        assert_eq!(l[0], "chn_1 · public · 2 revisions (1 deleted)");
        assert!(l[1].starts_with("v1  9e69f4c1  2026-"), "{}", l[1]);
        assert!(
            l[1].ends_with("live     claude-code/opus  \"Fix[31m legend colours\""),
            "{}",
            l[1]
        );
        assert!(
            l[2].starts_with("v2  00112233  ") && l[2].ends_with("deleted  2026-12-11T09:00:00Z"),
            "{}",
            l[2]
        );
    }
}
