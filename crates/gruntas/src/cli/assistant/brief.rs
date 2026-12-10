//! `gruntas brief [--refresh]` and `gruntas focus "<text>"` (the
//! assistant's D13, D15, R-AST-13).
//!
//! `gruntas brief` shows the latest brief the notebook keeps: its id, what
//! Gruntas wrote, the open decisions it numbered with Gruntas's
//! recommendation on each, the match score, any gap in what the designated
//! machine saw, and a pause. Everything in it is read from the records on
//! the registry, so it works whether or not the designated machine is
//! online, and says when runs wait for it. On a terminal, in the lease's
//! last 3 days or once it lapsed, it asks whether to keep the assistant on
//! for 30 more days, defaulting to no; a yes renews the lease
//! (`designation::renew`), keeping the epoch. Off a terminal it never asks.
//!
//! `--refresh` asks for a new brief: it writes the time of the ask into the
//! assistant record (`brief_asked`), which the designated daemon reads at
//! its next refresh and starts one brief run for, as the person's own
//! request. `gruntas focus` writes the focus into the assistant record,
//! which every run is handed. Both write the record, so both refuse off a
//! terminal, before anything is read.

use super::{World, lease_end, say};
use crate::cli::Ctx;
use crate::output::Format;
use gruntas_api::{Error, fail};
use gruntas_client::assistant::designation::{self, DesignationRefusal};
use gruntas_client::assistant::{AssistantRecord, Brief, Designation, MAX_FOCUS, Notebook};
use gruntas_client::lists::clean;
use gruntas_harness::assistant::shadow;
use serde_json::json;

/// `gruntas brief [--refresh]`.
pub(in crate::cli) fn brief(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if let Some(extra) = args.first() {
        return Err(fail(
            "bad_argument",
            format!(
                "`gruntas brief` takes no {:?}: `gruntas decide --brief <id> …` answers a brief",
                clean(extra)
            ),
        ));
    }
    if ctx.f.refresh {
        crate::cli::chain::need_person(
            ctx,
            "`gruntas brief --refresh` writes the assistant record",
            false,
        )?;
    }
    let w = World::load(ctx, "gruntas brief", true)?;
    let record = w.read()?;
    let Some(d) = record.current() else {
        return Err(off());
    };
    let waits = (!w.online.contains(&d.device)).then(|| {
        format!(
            "{} is offline: Gruntas's runs wait until it is back.",
            w.name(&d.device)
        )
    });
    if ctx.f.refresh {
        return refresh(ctx, &w, &record, waits);
    }
    let now = jiff::Timestamp::now();
    // The notebook a new machine takes over shows its briefs until it writes
    // its own.
    let notebook = super::notebook(&w, &record, true)?.unwrap_or_default();
    show(ctx, &w, &record, d, &notebook, waits.as_deref(), now)?;
    if designation::renewal_due(d, now)
        && ctx.format == Format::Human
        && crate::cli::chain::attended(ctx)
    {
        renewal(ctx, &w, &record, d)?;
    }
    Ok(())
}

fn off() -> Error {
    fail(
        "assistant_off",
        "the assistant is off: `gruntas assistant on` turns it on",
    )
}

/// `--refresh`: the ask written into the record.
fn refresh(
    ctx: &mut Ctx,
    w: &World,
    record: &AssistantRecord,
    waits: Option<String>,
) -> Result<(), Error> {
    let now = jiff::Timestamp::now();
    let (written, ()) = w.write(|r| {
        r.current().ok_or(DesignationRefusal::Off)?;
        Ok((
            AssistantRecord {
                brief_asked: Some(now.to_string()),
                ..r.clone()
            },
            (),
        ))
    })?;
    let machine = written.current().map_or_else(
        || {
            w.name(
                &record
                    .current()
                    .map(|d| d.device.clone())
                    .unwrap_or_default(),
            )
        },
        |d| w.name(&d.device),
    );
    let text = match &waits {
        Some(offline) => {
            format!("Asked for a new brief. {offline} `gruntas brief` shows it once it is written.")
        }
        None => format!(
            "Asked {machine} for a new brief: `gruntas brief` shows it once {machine} has written it."
        ),
    };
    say(
        ctx,
        &text,
        json!({ "asked": now.to_string(), "machine": machine, "online": waits.is_none() }),
    )
}

/// The latest brief, or why there is none yet, with the score, any gap,
/// a pause, and whether the designated machine is offline.
fn show(
    ctx: &mut Ctx,
    w: &World,
    record: &AssistantRecord,
    d: &Designation,
    notebook: &Notebook,
    waits: Option<&str>,
    now: jiff::Timestamp,
) -> Result<(), Error> {
    let latest = notebook.briefs.last();
    let score = shadow::score(notebook, now);
    // A pause carries over with the notebook a new machine takes over, as
    // the status line shows it.
    let paused = notebook
        .pause
        .as_ref()
        .filter(|p| !designation::pause_lifted(p, record));
    if ctx.format != Format::Human {
        let data = json!({
            "brief": latest.map(|b| brief_json(w, notebook, b)),
            "score": { "matched": score.matched, "answered": score.answered },
            "paused": paused.map(|p| json!({ "reason": p.reason, "since": p.since })),
            "machine": w.name(&d.device),
            "online": waits.is_none(),
            "renewalDue": designation::renewal_due(d, now),
        });
        let summary = latest.map_or_else(
            || "No brief yet".to_string(),
            |b| format!("{} {}", if b.wrap { "Wrap" } else { "Brief" }, clean(&b.id)),
        );
        return crate::cli::sessions::emit_data(ctx, data, summary);
    }
    let mut out = String::new();
    match latest {
        Some(b) => out += &brief_text(w, notebook, b),
        None => {
            out += &format!(
                "No brief yet: Gruntas writes the first at {} on {} (its local time), or ask for one with `gruntas brief --refresh`.\n",
                clean(record.brief_time().unwrap_or(&d.brief)),
                w.name(&d.device)
            )
        }
    }
    out += &format!("\n{score}\n");
    if let Some(p) = paused {
        out += &format!("{}\n", gruntas_harness::assistant::caps::Paused(p.reason));
    }
    if let Some(offline) = waits {
        out += &format!("{offline}\n");
    }
    let _ = write!(ctx.io.stdout, "{out}");
    Ok(())
}

/// A brief as the terminal shows it.
fn brief_text(w: &World, notebook: &Notebook, b: &Brief) -> String {
    let mut out = format!(
        "{} {} · {}\n\n",
        if b.wrap { "Evening wrap" } else { "Brief" },
        clean(&b.id),
        when(&b.at)
    );
    for line in b.text.lines() {
        out += &format!("{}\n", clean(line));
    }
    for g in &b.gaps {
        out += &format!(
            "\nGruntas may have missed changes on {} from {} to {}: it was not in touch with it for that long.\n",
            w.name(&g.machine),
            when(&g.from),
            when(&g.to)
        );
    }
    if b.decisions.is_empty() {
        out += "\nNothing waits on you.\n";
        return out;
    }
    out += "\nWaiting on you:\n";
    for item in &b.decisions {
        let question = if item.question.is_empty() {
            format!("decision {}", clean(&item.decision))
        } else {
            clean(&item.question)
        };
        out += &format!(
            "  {}. {question}  (on {})\n",
            item.number,
            w.name(&item.machine)
        );
        if !item.options.is_empty() {
            let options: Vec<String> = item
                .options
                .iter()
                .map(|o| format!("{}) {}", clean(&o.id), clean(&o.label)))
                .collect();
            out += &format!("     {}\n", options.join("   "));
        }
        if let Some(r) = notebook
            .recommendations
            .iter()
            .find(|r| r.decision == item.decision && r.machine.eq_ignore_ascii_case(&item.machine))
        {
            let label = item
                .options
                .iter()
                .find(|o| o.id == r.option)
                .map(|o| format!(" ({})", clean(&o.label)))
                .unwrap_or_default();
            out += &format!(
                "     Gruntas recommends {}{label}: {}\n",
                clean(&r.option),
                clean(&r.why)
            );
        }
    }
    let dashes = vec!["<a-f|->"; b.decisions.len()].join(" ");
    out += &format!(
        "\nAnswer them in one line: gruntas decide --brief {} {dashes}\n",
        clean(&b.id)
    );
    out
}

fn brief_json(w: &World, notebook: &Notebook, b: &Brief) -> serde_json::Value {
    let decisions: Vec<_> = b
        .decisions
        .iter()
        .map(|item| {
            let rec = notebook.recommendations.iter().find(|r| r.decision == item.decision && r.machine.eq_ignore_ascii_case(&item.machine));
            json!({
                "number": item.number,
                "machine": w.name(&item.machine),
                "decision": clean(&item.decision),
                "question": clean(&item.question),
                "options": item.options.iter().map(|o| json!({ "id": clean(&o.id), "label": clean(&o.label) })).collect::<Vec<_>>(),
                "recommendation": rec.map(|r| json!({ "option": clean(&r.option), "why": clean(&r.why) })),
            })
        })
        .collect();
    let gaps: Vec<_> = b
        .gaps
        .iter()
        .map(|g| json!({ "machine": w.name(&g.machine), "from": g.from, "to": g.to }))
        .collect();
    let text: Vec<String> = b.text.lines().map(clean).collect();
    json!({ "id": clean(&b.id), "at": b.at, "wrap": b.wrap, "text": text.join("\n"), "decisions": decisions, "gaps": gaps })
}

/// An RFC 3339 time as the terminal shows it.
fn when(at: &str) -> String {
    at.parse::<jiff::Timestamp>().map_or_else(
        |_| clean(at),
        |t| t.strftime("%Y-%m-%d %H:%M UTC").to_string(),
    )
}

/// The lease prompt (D13): a yes renews it, keeping the epoch; anything
/// else leaves it.
fn renewal(
    ctx: &mut Ctx,
    w: &World,
    record: &AssistantRecord,
    d: &Designation,
) -> Result<(), Error> {
    let since = d.lease_start.parse::<jiff::Timestamp>().map_or_else(
        |_| clean(&d.lease_start),
        |t| t.strftime("%Y-%m-%d").to_string(),
    );
    let lapsed = designation::lease_lapses(d).is_none_or(|t| t <= jiff::Timestamp::now());
    let lease = if lapsed {
        format!("its lease ended {}", lease_end(d))
    } else {
        format!("its lease ending {}", lease_end(d))
    };
    let question = format!(
        "The assistant has been on since {since} on {}, {lease}. Keep it on for 30 more days? [y/N]",
        w.name(&d.device)
    );
    if !matches!(
        crate::cli::chain::ask_key(ctx, &question, &[]).as_str(),
        "y" | "yes"
    ) {
        let when = if lapsed {
            "Its lease ended"
        } else {
            "The assistant stops when its lease ends,"
        };
        let _ = writeln!(
            ctx.io.stderr,
            "Not renewed. {when} {}. `gruntas brief` or `gruntas assistant on` there asks again.",
            lease_end(d)
        );
        return Ok(());
    }
    let now = jiff::Timestamp::now();
    let (written, _) = w.write(|r| designation::renew(r, record.epoch, now))?;
    let ends = written.current().map_or_else(String::new, lease_end);
    let _ = writeln!(
        ctx.io.stderr,
        "The assistant's lease is renewed: it ends {ends}. The epoch is unchanged ({}).",
        written.epoch
    );
    Ok(())
}

/// `gruntas focus ["<text>"]`: bare, the focus; with words, the focus
/// written, on a terminal only; `""` clears it.
pub(in crate::cli) fn focus(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if args.is_empty() {
        let w = World::load(ctx, "gruntas focus", false)?;
        let r = w.read()?;
        let text = r.focus.as_deref().map_or_else(
            || "No focus is set: `gruntas focus \"<text>\"` sets one.".to_string(),
            |f| format!("Gruntas's focus: {}", clean(f)),
        );
        return say(
            ctx,
            &text,
            json!({ "focus": r.focus.as_deref().map(clean) }),
        );
    }
    crate::cli::chain::need_person(ctx, "`gruntas focus` writes the assistant record", false)?;
    let given = clean(&args.join(" "));
    if given.chars().count() > MAX_FOCUS {
        return Err(fail(
            "focus_too_long",
            format!(
                "the focus is {} characters, and Gruntas takes {MAX_FOCUS} at most",
                given.chars().count()
            ),
        ));
    }
    let w = World::load(ctx, "gruntas focus", true)?;
    let focus = (!given.is_empty()).then_some(given);
    let (written, ()) = w
        .write(|r| {
            r.current().ok_or(DesignationRefusal::Off)?;
            Ok((
                AssistantRecord {
                    focus: focus.clone(),
                    ..r.clone()
                },
                (),
            ))
        })
        .map_err(|e| {
            if e.code() == DesignationRefusal::Off.code() {
                off()
            } else {
                e
            }
        })?;
    let d = written
        .current()
        .map(|d| d.device.clone())
        .unwrap_or_default();
    let mut text = match &focus {
        Some(f) => format!("Gruntas's focus is now: {f}"),
        None => "Gruntas's focus is cleared.".to_string(),
    };
    if !w.online.contains(&d) {
        text += &format!(
            "\n{} is offline: Gruntas's runs wait until it is back, and take the focus then.",
            w.name(&d)
        );
    }
    say(
        ctx,
        &text,
        json!({ "focus": focus, "online": w.online.contains(&d) }),
    )
}
