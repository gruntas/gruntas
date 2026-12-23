//! `gruntas budget`: what teammates spent on this machine's shared keys
//! (the clusters spec, R-CLU-24). The owner lends a shareable instance and
//! pays its bill, so they see who used it and how much — one row per
//! teammate and instance, tokens and priced cost — and never what: the
//! ledger (`gruntas_harness::spend`) holds no content to show. The same
//! rows reach the owner's other machines in the announcement, where
//! `gruntas machines` shows them (`line`).

use super::Ctx;
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::presence::TeammateSpend;
use gruntas_harness::spend::{self, Reader};
use serde_json::json;
use std::io::Write;

pub(super) fn budget(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if let Some(a) = args.first() {
        return Err(Problem::new(
            "bad_argument",
            format!("gruntas budget takes no argument, got {a:?}"),
        )
        .fix(
            "For one session's spend",
            format!("gruntas sessions budget {a}"),
        )
        .into());
    }
    let home = gruntas_api::home::get()?;
    let turns = spend::read(&home).map_err(|e| {
        fail(
            "spend_unreadable",
            format!("could not read {}: {e}", spend::ledger(&home).display()),
        )
    })?;
    // This machine is its owner's: a device is a person's, so whoever reads
    // its ledger here is the owner.
    let rows = spend::totals(spend::seen_by(&turns, Reader::Owner));
    // Folded from 0.0: an empty sum is -0.0, which JSON would print.
    let total = rows.iter().fold(0.0, |a, r| a + r.usd);
    let unpriced = rows.iter().any(|r| r.unpriced);
    if ctx.format != Format::Human {
        return ctx.emit(
            &json!({ "teammates": rows, "totalUsd": total, "unpriced": unpriced }).to_string(),
        );
    }
    let out = &mut ctx.io.stdout;
    if rows.is_empty() {
        let _ = writeln!(
            out,
            "No teammate has run a session on this machine's shared keys."
        );
        return Ok(());
    }
    let _ = writeln!(out, "What teammates spent on this machine's shared keys:");
    let cells: Vec<[String; 5]> = rows
        .iter()
        .map(|r| {
            [
                printable(&r.name),
                printable(&r.instance),
                sessions(r.sessions),
                format!("{} tokens", grouped(r.tokens)),
                cost(r),
            ]
        })
        .collect();
    let width = |c: usize| {
        cells
            .iter()
            .map(|r| r[c].chars().count())
            .max()
            .unwrap_or(0)
    };
    let w = [width(0), width(1), width(2), width(3)];
    for [name, instance, n, tokens, usd] in &cells {
        let _ = writeln!(
            out,
            "  {name:<a$}  {instance:<b$}  {n:<c$}  {tokens:>d$}  {usd}",
            a = w[0],
            b = w[1],
            c = w[2],
            d = w[3]
        );
    }
    let total = if unpriced {
        format!(
            "At least {} in all, as some calls have no price",
            usd(total)
        )
    } else {
        format!("{} in all", usd(total))
    };
    let _ = writeln!(
        out,
        "{total}. Who and how much, never what: their sessions are sealed to them."
    );
    Ok(())
}

/// One row as `gruntas machines` shows it under a shared machine.
#[cfg(unix)]
pub(super) fn line(r: &TeammateSpend) -> String {
    format!(
        "teammate {} on {}: {}, {} tokens, {}",
        printable(&r.name),
        printable(&r.instance),
        sessions(r.sessions),
        grouped(r.tokens),
        cost(r)
    )
}

fn sessions(n: u32) -> String {
    if n == 1 {
        "1 session".into()
    } else {
        format!("{n} sessions")
    }
}

fn cost(r: &TeammateSpend) -> String {
    match (r.unpriced, r.usd > 0.0) {
        (true, false) => "no price".into(),
        (true, true) => format!("at least {}", usd(r.usd)),
        (false, _) => usd(r.usd),
    }
}

fn usd(v: f64) -> String {
    format!("${v:.2}")
}

/// 1815 as 1,815.
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

fn printable(s: &str) -> String {
    super::sync::printable(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_read_in_groups_of_three() {
        assert_eq!(
            [grouped(0), grouped(999), grouped(1000), grouped(1_234_567)],
            ["0", "999", "1,000", "1,234,567"]
        );
    }

    #[test]
    #[cfg(unix)]
    fn an_unpriced_row_says_its_cost_is_a_floor() {
        let r = TeammateSpend {
            name: "Dana".into(),
            instance: "gw".into(),
            sessions: 1,
            tokens: 1200,
            usd: 0.5,
            unpriced: true,
            ..TeammateSpend::default()
        };
        assert_eq!(
            line(&r),
            "teammate Dana on gw: 1 session, 1,200 tokens, at least $0.50"
        );
    }
}
