//! `gruntas decide <decision> <option|text…>` (lists-and-decisions R-DEC-8,
//! D9, D10): an answer to a decision. When the central store holds it, the
//! answer is a signed intent there (central state D11–D13,
//! `sync::answers`), which the daemon hosting the list's holder rules on
//! and applies — at once when that is this machine's — and the command
//! says where it stands (D19). A person's answer from a terminal counts as
//! a person's only on the holder's own machine (D12), so elsewhere it is
//! refused, pointing there or at the phone. A decision no longer open (a
//! rule's answer a person replaces until it is applied, the assistant's
//! D10), or one the store does not hold, is answered as before the store,
//! as this machine's owning daemon takes every answer
//! (`sync::lists::answer`).
//!
//! Run from within an agent's session (its harness among this process's
//! ancestors), it is that agent's answer, terminal or not, held to the
//! setting and never the asking session's own. Otherwise, on a terminal it
//! is a person's answer, which passes the `decide` setting as a person
//! passes `steer`; off one an agent's with no session (a script), which
//! is refused (`sync::lists::answer`).
//!
//! A terminal is taken as a person's, as `config set steer` takes one
//! (D9): an agent that leaves its session's process tree for a terminal of
//! its own (`tmux new -d`, `setsid` under `script`) is not found by
//! `mcp::enclosing_session`, and answers as a person. Ancestry makes that a
//! deliberate act, not an accident; proving a person is there would take
//! a confirmation the agent can't give, which this build doesn't ask. The person is the one this
//! machine's registry key speaks for, the device this machine. A decision
//! on another machine is answered there, or by an agent with gruntas_decide.
//!
//! `gruntas decide --brief <brief> <option|-…>` (the assistant's D15):
//! the decisions a brief numbered, answered in its order, one option or
//! `-` (skip) each, from the brief kept in the notebook. A decision is
//! answered only while it is open and unchanged since the brief showed it
//! (its `fingerprint` the brief's), judged inside the same change as the
//! answer; every other one is skipped and named with why, as is one on
//! another machine, which takes a person's answer only on its own terminal.

use super::Ctx;
use super::synced::{keys, signed};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::{Error, fail};
use gruntas_client::assistant::fingerprint;
use gruntas_client::host_command::DecideRequest;
use gruntas_client::lists::{Choice, DecisionState, OPTION_IDS, Refusal, clean};
use gruntas_client::protocol::{Origin, OriginKind};
use gruntas_harness::sync::records::{Keeper, Reader, Registry};
use serde_json::json;

pub(super) fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if ctx.f.given.contains("brief") {
        return brief(ctx, args);
    }
    let [decision, words @ ..] = args else {
        return Err(usage());
    };
    if words.is_empty() {
        return Err(usage());
    }
    let choice = match words {
        [one] if OPTION_IDS.contains(&one.as_str()) => Choice::Option(one.clone()),
        _ => Choice::Text(words.join(" ")),
    };
    let origin = origin(ctx);
    let k = keys(ctx)?;
    let user = signed(ctx, &k, "gruntas decide")?.user_id()?;
    let env = ctx.io.env;
    let dir = gruntas_harness::daemon::dir(env).map_err(|e| fail("no_daemon_dir", e))?;
    let sessions = gruntas_harness::log::sessions_dir(env)?;
    super::synced::install_store_lists(ctx);
    if let Some(shared) = gruntas_harness::sync::shared_lists::installed()
        && let Ok(Some((held, d))) = gruntas_harness::sync::answers::find(&shared, decision.trim())
        && d.state == DecisionState::Open
    {
        return through_store(
            ctx,
            &shared,
            &held,
            &dir,
            &sessions,
            decision.trim(),
            choice,
            &origin,
        );
    }
    let request = DecideRequest {
        decision: decision.trim().to_string(),
        choice,
        origin,
        approval: None,
    };
    let decided = gruntas_harness::sync::lists::answer(
        &dir,
        &sessions,
        &user,
        &k.device.to_string(),
        &request,
        jiff::Timestamp::now(),
    )
    .map_err(|e| {
        fail(
            "lists_unreadable",
            format!("this machine's lists could not be read or written: {e}"),
        )
    })?;
    let d = match decided {
        Ok(d) => d,
        Err(r) if r.code() == "unknown_decision" => {
            return Err(fail(
                r.code(),
                format!(
                    "{r}. gruntas decide answers this machine's decisions. One on another machine is answered there, or by an agent with gruntas_decide"
                ),
            ));
        }
        Err(r) => return Err(fail(r.code(), r.to_string())),
    };
    let mut summary = format!("Decision {} is answered: {}", d.id, won(&d));
    if let Some(Choice::Option(was)) = d
        .answer
        .as_ref()
        .and_then(|a| a.replaced.as_ref())
        .filter(|_| d.state == DecisionState::Answered)
    {
        summary += &format!(
            ", replacing Gruntas's answer under a rule (option {}): the agent is handed yours to apply instead",
            clean(was)
        );
    }
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = json!({ "decision": d.id, "state": d.state, "answer": d.answer });
    super::sessions::emit_data(ctx, data, summary)
}

/// `choice` on the store's decision `decision`, of the list record `held`,
/// written as an intent (central state D11), ruled on and applied at once
/// when this machine hosts the holder; where it stands said.
#[allow(clippy::too_many_arguments)]
fn through_store(
    ctx: &mut Ctx,
    shared: &gruntas_harness::sync::shared_lists::Shared,
    held: &gruntas_harness::sync::shared_lists::Held,
    dir: &std::path::Path,
    sessions: &std::path::Path,
    decision: &str,
    choice: Choice,
    origin: &Origin,
) -> Result<(), Error> {
    use gruntas_harness::sync::answers;
    let holder = held.record.list.holder.session.clone();
    let now = jiff::Timestamp::now;
    let host = shared.host_of(&holder, now()).ok().flatten();
    // The holder's machine as its ruler takes it (`answers::holds`): the
    // one whose head names the holder, else the one that hosted it.
    let (here, hosted) = (
        |s: &str| gruntas_harness::sync::lists::here(dir, s),
        |s: &str| gruntas_harness::sync::lists::hosted(dir, s),
    );
    let h = answers::Holder {
        dir,
        sessions,
        here: &here,
        hosted: &hosted,
    };
    let mine = answers::holds(&h, shared, held, now());
    let person = origin.kind == OriginKind::Person;
    if person && !mine {
        let at = host.map_or(held.signer, |(d, _)| d);
        let machine = shared
            .chain()
            .devices()
            .iter()
            .find(|d| d.id() == at)
            .map_or_else(
                || "the machine holding its list".to_string(),
                |d| clean(&d.name),
            );
        return Err(Problem::new("not_holders_machine", format!("Decision {} is held on {machine}", clean(decision)))
            .why(format!("A person answers it on {machine}'s terminal or from your phone. From this terminal it would count as an agent's answer"))
            .fix_elsewhere(format!("Answer it on {machine}"), format!("gruntas decide {} <answer>", clean(decision)))
            .into());
    }
    let attended = origin.attendance != Some(gruntas_client::protocol::Attendance::Unattended);
    let intent_origin = match person {
        true => gruntas_client::store::intent::IntentOrigin {
            kind: OriginKind::Person,
            session: None,
            attended: true,
            via: None,
            role: None,
            ancestry: Vec::new(),
        },
        false => answers::origin_of(
            origin.kind,
            origin.session_id.as_deref(),
            attended,
            None,
            sessions,
        ),
    };
    let a = answers::Answering {
        decision: decision.to_string(),
        choice,
        origin: intent_origin,
        verified: false,
    };
    let mut st = match answers::send(shared, &a, None, now()) {
        Ok(Ok(st)) => st,
        Ok(Err(r)) => return Err(fail(r.code(), r.to_string())),
        Err(why) => {
            return Err(fail(
                "store_unreachable",
                format!("the answer could not be written to the store: {why}"),
            ));
        }
    };
    // This machine hosts the holder: its ruling, and the apply, now.
    if mine {
        if let Err(why) = answers::rule(&h, shared, now()) {
            eprintln!(
                "gruntas: the answer is in the store, and this machine could not rule on it yet ({why}); its daemon does"
            );
        }
        if let Ok(Some(again)) = answers::status(shared, &st.answer, now()) {
            st = again;
        }
    } else {
        // A machine online rules within a few seconds: its word.
        st = answers::settle(shared, st, std::time::Duration::from_secs(8));
    }
    if let Some(code) = answers::refusal_code(&st.progress) {
        return Err(fail(
            code,
            format!("decision {}: {}", clean(decision), st.line()),
        ));
    }
    let mut summary = format!("Decision {}: {}", clean(decision), st.line());
    if matches!(
        st.progress,
        gruntas_client::store::fold::Progress::Accepted { applied: true, .. }
    ) {
        summary = format!(
            "Decision {} is answered: {} · {}",
            clean(decision),
            won(&st.decision),
            st.line()
        );
        if let Some(by) = answers::answered_by(&st.decision).filter(|_| !person) {
            summary += &format!(" ({by})");
        }
    }
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    let data = json!({ "decision": clean(decision), "answer": st.answer, "progress": st.progress, "line": st.line(), "machine": st.machine, "state": st.decision.state, "answered": st.decision.answer });
    super::sessions::emit_data(ctx, data, summary)
}

/// Who is answering: the agent whose session this runs in, else a person
/// on a terminal with no agent's marker around (`cli::origin`, so a yes
/// only a person gives — a rename's, machine names D10 — is never an
/// agent's on a terminal of its own), else an agent with no session (a
/// script).
fn origin(ctx: &Ctx) -> Origin {
    match crate::mcp::enclosing_session(ctx.io.env) {
        Some(r) => Origin {
            role: None,
            kind: OriginKind::Agent,
            session_id: Some(r.session_id),
            device: None,
            attendance: r.attendance,
            via: None,
        },
        None => Origin {
            role: None,
            kind: if super::chain::attended(ctx) && !super::origin::has_agent_marker(ctx.io.env) {
                OriginKind::Person
            } else {
                OriginKind::Agent
            },
            session_id: None,
            device: None,
            attendance: None,
            via: None,
        },
    }
}

/// One of a brief's decisions as `--brief` left it.
struct Outcome {
    number: u32,
    decision: String,
    /// The answer given, or why it was skipped.
    answered: Option<String>,
    skipped: Option<String>,
}

/// `gruntas decide --brief <brief> <option|-…>`.
fn brief(ctx: &mut Ctx, words: &[String]) -> Result<(), Error> {
    let id = ctx.f.brief.trim().to_string();
    if id.is_empty() || words.is_empty() {
        return Err(brief_usage());
    }
    if let Some(w) = words
        .iter()
        .find(|w| *w != "-" && !OPTION_IDS.contains(&w.as_str()))
    {
        return Err(fail(
            "bad_arguments",
            format!(
                "{:?} is not an option: each of a brief's decisions takes an option's id (a to f), or - to skip it",
                clean(w)
            ),
        ));
    }
    let origin = origin(ctx);
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas decide --brief")?;
    let user = api.user_id()?;
    let mut keeper = Keeper::new(k.device, None);
    let reader = Reader {
        person: &user,
        keys: &k.user,
        chain: &k.chain,
    };
    if let Some(p) = keeper.refresh(&Registry(&api), &reader).into_iter().next() {
        return Err(fail(
            &p.code(),
            format!("the assistant's notebook, which keeps the briefs, could not be read: {p}"),
        ));
    }
    let briefs = keeper
        .notebook()
        .map(|o| o.record.briefs.clone())
        .unwrap_or_default();
    let Some(b) = briefs.into_iter().find(|b| b.id == id) else {
        return Err(Problem::new(
            "unknown_brief",
            format!(
                "No brief {:?} among the last {} kept",
                clean(&id),
                gruntas_client::assistant::MAX_BRIEFS
            ),
        )
        .fix("See the newest, with its id", "gruntas brief")
        .into());
    };
    if words.len() > b.decisions.len() {
        return Err(fail(
            "bad_arguments",
            format!(
                "brief {} numbers {} decisions, and {} answers were given",
                clean(&b.id),
                b.decisions.len(),
                words.len()
            ),
        ));
    }
    let me = k.device.to_string();
    let my_name = k
        .chain
        .devices()
        .iter()
        .find(|d| d.id() == k.device)
        .map(|d| d.name.clone());
    // A machine by the name the device list gives it, else as the brief kept it.
    let machine = |m: &str| {
        k.chain
            .devices()
            .iter()
            .find(|d| d.id().to_string().eq_ignore_ascii_case(m))
            .map_or_else(|| clean(m), |d| clean(&d.name))
    };
    let env = ctx.io.env;
    let dir = gruntas_harness::daemon::dir(env).map_err(|e| fail("no_daemon_dir", e))?;
    let sessions = gruntas_harness::log::sessions_dir(env)?;
    super::synced::install_store_lists(ctx);
    let mut outcomes = Vec::new();
    for (i, item) in b.decisions.iter().enumerate() {
        let mut o = Outcome {
            number: item.number,
            decision: clean(&item.decision),
            answered: None,
            skipped: None,
        };
        let here = item.machine.eq_ignore_ascii_case(&me)
            || my_name.as_deref() == Some(item.machine.as_str());
        let Some(word) = words.get(i) else {
            o.skipped = Some("no answer given".into());
            outcomes.push(o);
            continue;
        };
        if word == "-" {
            o.skipped = Some("as you asked".into());
        } else if !here {
            o.skipped = Some(format!(
                "it is on {}, which takes your answer on its own terminal. Run gruntas decide {} {word} there",
                machine(&item.machine),
                o.decision
            ));
        } else {
            let request = DecideRequest {
                decision: item.decision.clone(),
                choice: Choice::Option(word.clone()),
                origin: origin.clone(),
                approval: None,
            };
            let fits = |d: &gruntas_client::lists::Decision| {
                if d.state != DecisionState::Open {
                    return Err(Refusal::Invalid(format!(
                        "it is {} already",
                        state_word(d.state)
                    )));
                }
                if fingerprint(d) != item.fingerprint {
                    return Err(Refusal::Invalid(
                        "it changed since the brief. Read it again with gruntas brief".into(),
                    ));
                }
                Ok(())
            };
            let decided = gruntas_harness::sync::lists::answer_if(
                &dir,
                &sessions,
                &user,
                &me,
                &request,
                jiff::Timestamp::now(),
                fits,
            )
            .map_err(|e| {
                fail(
                    "lists_unreadable",
                    format!("this machine's lists could not be read or written: {e}"),
                )
            })?;
            match decided {
                Ok(d) => o.answered = Some(won(&d)),
                Err(Refusal::UnknownDecision(_)) => {
                    o.skipped = Some("it is no longer on this machine".into())
                }
                Err(r) => o.skipped = Some(r.to_string()),
            }
        }
        outcomes.push(o);
    }
    let answered = outcomes.iter().filter(|o| o.answered.is_some()).count();
    let summary = format!(
        "{} {}: {answered} answered, {} skipped",
        if b.wrap { "Wrap" } else { "Brief" },
        clean(&b.id),
        outcomes.len() - answered
    );
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        for o in &outcomes {
            let said = match (&o.answered, &o.skipped) {
                (Some(a), _) => format!("answered {a}"),
                (_, Some(why)) => format!("skipped: {why}"),
                _ => String::new(),
            };
            let _ = writeln!(
                ctx.io.stdout,
                "  {}. decision {} {said}",
                o.number, o.decision
            );
        }
        return Ok(());
    }
    let items: Vec<_> = outcomes.iter().map(|o| json!({ "number": o.number, "decision": o.decision, "answered": o.answered, "skipped": o.skipped })).collect();
    super::sessions::emit_data(
        ctx,
        json!({ "brief": clean(&b.id), "decisions": items }),
        summary,
    )
}

fn state_word(s: DecisionState) -> &'static str {
    match s {
        DecisionState::Open => "open",
        DecisionState::Answered => "answered",
        DecisionState::Applied => "applied",
        DecisionState::Withdrawn => "withdrawn",
    }
}

/// The answer that won on `d`, as a line says it.
fn won(d: &gruntas_client::lists::Decision) -> String {
    d.answer
        .as_ref()
        .map(|a| match &a.choice {
            Choice::Option(o) => format!(
                "option {o} ({})",
                d.options
                    .iter()
                    .find(|x| x.id == *o)
                    .map(|x| clean(&x.label))
                    .unwrap_or_default()
            ),
            Choice::Text(t) => format!("{:?}", clean(t)),
        })
        .unwrap_or_default()
}

fn brief_usage() -> Error {
    Problem::new(
        "missing_argument",
        "Pass the brief and an answer for each of its decisions, in order",
    )
    .why("A - skips one")
    .fix("Like this", "gruntas decide --brief <brief-id> <a-f | -> …")
    .into()
}

fn usage() -> Error {
    Problem::new("missing_argument", "Pass the decision and the answer")
        .fix(
            "Like this",
            "gruntas decide <decision-id> <a-f | your answer in words>",
        )
        .into()
}
