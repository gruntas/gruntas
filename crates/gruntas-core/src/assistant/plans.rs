//! Plans (the assistant's D3, D11): what the designated daemon stores when
//! a run proposes one, what `gruntas ok` prints and writes when the person
//! approves one, and when either is dropped. Pure code over the two
//! records; the daemon that carries a plan out, and the target that judges
//! each step (`basis::plan_step`), are gruntas-harness's.
//!
//! Model-written text is cleaned twice (D11): when stored (`propose`, which
//! removes control and bidirectional characters rather than refusing them)
//! and when printed (`show`, which cleans every field again, so a notebook
//! written by an older or hostile build prints nothing that moves the
//! cursor or reorders a line). What is printed is the stored steps, never
//! text a run rendered for them.

use super::{
    ApprovedPlan, AssistantRecord, CLOCK_SKEW_SECONDS, MAX_STEP_TEXT, MAX_STEPS, Notebook,
    PLAN_SECONDS, Plan, Step,
};
use crate::e2e::DeviceId;
use crate::lists::{Refusal, clean};

/// `step` as the notebook stores it: its text with control and
/// bidirectional characters removed and held to `MAX_STEP_TEXT`, every
/// other field as given (`Step::check` refuses a target that needed
/// cleaning: a target is compared, not read).
pub fn cleaned(step: Step) -> Step {
    let text = |t: String| clean(&t).chars().take(MAX_STEP_TEXT).collect::<String>();
    match step {
        Step::Message {
            machine,
            session,
            text: t,
        } => Step::Message {
            machine,
            session,
            text: text(t),
        },
        Step::Interrupt { machine, session } => Step::Interrupt { machine, session },
        Step::Delegate {
            machine,
            repository,
            directory,
            harness,
            account,
            model,
            text: t,
        } => Step::Delegate {
            machine,
            repository,
            directory,
            harness,
            account,
            model,
            text: text(t),
        },
    }
}

/// Whether the proposal `p` was proposed more than 30 minutes before `now`
/// (D3), or at a time that does not read.
pub fn proposal_lapsed(p: &Plan, now: jiff::Timestamp) -> bool {
    p.proposed_at
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|at| {
            at.checked_add(jiff::SignedDuration::from_secs(PLAN_SECONDS))
                .ok()
        })
        .is_none_or(|until| now > until)
}

/// Whether the approval `a` expired by `now` (D11): 30 minutes after its
/// approval, with the 2 minutes machines' clocks may differ by.
pub fn expired(a: &ApprovedPlan, now: jiff::Timestamp) -> bool {
    let until = a
        .approved_at
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|at| {
            at.checked_add(jiff::SignedDuration::from_secs(
                PLAN_SECONDS + CLOCK_SKEW_SECONDS,
            ))
            .ok()
        });
    until.is_none_or(|until| now > until)
}

/// The plan `id` of `steps`, cleaned (`cleaned`) and checked, stored in
/// `notebook` as proposed at `now`. First the proposals that lapsed are
/// dropped (D3), unless `record`, the current assistant record, holds an
/// approval of theirs still in force: an approved plan stays until it
/// expires, so its steps can still be sent. The daemon mints `id`; a plan
/// by that id already there is refused. Ids are never reused: a step's
/// hash covers its plan's id and place, and a target refuses a hash it
/// ran in the last `KEEP_USED_DAYS` (gruntas-harness's `sync::plans`).
pub fn propose(
    notebook: &mut Notebook,
    record: &AssistantRecord,
    id: &str,
    steps: Vec<Step>,
    now: jiff::Timestamp,
) -> Result<Plan, Refusal> {
    if steps.len() > MAX_STEPS {
        return Err(Refusal::Cap {
            what: format!("a plan's steps ({})", steps.len()),
            most: MAX_STEPS,
        });
    }
    let plan = Plan {
        id: id.to_string(),
        steps: steps.into_iter().map(cleaned).collect(),
        proposed_at: now.to_string(),
    };
    plan.check()?;
    notebook
        .plans
        .retain(|p| !proposal_lapsed(p, now) || in_force(record, &p.id, now).is_some());
    if notebook.plans.iter().any(|p| p.id == plan.id) {
        return Err(Refusal::Invalid(format!(
            "plan {:?} is proposed already",
            clean(&plan.id)
        )));
    }
    notebook.plans.push(plan.clone());
    Ok(plan)
}

/// Why `gruntas ok` approves nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApproveRefusal {
    /// The assistant is off: an approval would be void at once.
    Off,
    /// No proposed plan by that id in the notebook.
    NoPlan { plan: String },
    /// It was proposed more than 30 minutes ago.
    Lapsed { plan: String },
    /// It is not a plan a notebook takes.
    Invalid(Refusal),
}

impl ApproveRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            ApproveRefusal::Off => "assistant_off",
            ApproveRefusal::NoPlan { .. } => "no_plan",
            ApproveRefusal::Lapsed { .. } => "plan_lapsed",
            ApproveRefusal::Invalid(r) => r.code(),
        }
    }
}

impl std::fmt::Display for ApproveRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApproveRefusal::Off => f.write_str(
                "the assistant is off, so no plan runs — `gruntas assistant on` turns it on",
            ),
            ApproveRefusal::NoPlan { plan } => write!(
                f,
                "Gruntas proposed no plan {:?} — ask for it again",
                clean(plan)
            ),
            ApproveRefusal::Lapsed { plan } => write!(
                f,
                "plan {:?} was proposed more than {} minutes ago and is dropped — ask for it again",
                clean(plan),
                PLAN_SECONDS / 60
            ),
            ApproveRefusal::Invalid(r) => write!(f, "the plan is refused: {r}"),
        }
    }
}

/// The proposed plan `id` in `notebook`, as `gruntas ok` approves it: there,
/// proposed within 30 minutes, and one a notebook takes.
pub fn proposed<'n>(
    notebook: &'n Notebook,
    id: &str,
    now: jiff::Timestamp,
) -> Result<&'n Plan, ApproveRefusal> {
    let p = notebook
        .plans
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| ApproveRefusal::NoPlan {
            plan: id.to_string(),
        })?;
    if proposal_lapsed(p, now) {
        return Err(ApproveRefusal::Lapsed {
            plan: id.to_string(),
        });
    }
    p.check().map_err(ApproveRefusal::Invalid)?;
    Ok(p)
}

/// `record` with `plan` approved by the device `me` at `now` (D11): its
/// steps' hashes, the time and the record's current epoch, replacing any
/// earlier approval of it; approvals that expired, or were made under
/// another epoch (void), are dropped (D3).
pub fn approve(
    record: &AssistantRecord,
    plan: &Plan,
    me: &DeviceId,
    now: jiff::Timestamp,
) -> Result<AssistantRecord, ApproveRefusal> {
    if record.current().is_none() {
        return Err(ApproveRefusal::Off);
    }
    plan.check().map_err(ApproveRefusal::Invalid)?;
    let mut out = record.clone();
    out.plans
        .retain(|a| a.plan != plan.id && a.epoch == record.epoch && !expired(a, now));
    out.plans.push(ApprovedPlan {
        plan: plan.id.clone(),
        steps: plan.hashes(),
        approved_at: now.to_string(),
        epoch: record.epoch,
        device: me.to_string(),
    });
    Ok(out)
}

/// The approval of `plan` in `record` still in force at `now`: under the
/// current epoch and unexpired.
pub fn in_force<'r>(
    record: &'r AssistantRecord,
    plan: &str,
    now: jiff::Timestamp,
) -> Option<&'r ApprovedPlan> {
    record.current()?;
    record
        .plans
        .iter()
        .find(|a| a.plan == plan && a.epoch == record.epoch && !expired(a, now))
}

/// `plan`'s steps as `gruntas ok` prints them (D11): numbered, each field
/// cleaned again, machines by the names `machine` gives their device ids
/// and the ids' first 8 characters, so two machines of one name differ.
/// One line per field, so nothing a step says passes for another step.
pub fn show(plan: &Plan, machine: &dyn Fn(&str) -> String) -> String {
    let mut out = format!(
        "Plan {} — {} step{}:\n",
        clean(&plan.id),
        plan.steps.len(),
        if plan.steps.len() == 1 { "" } else { "s" }
    );
    for (i, s) in plan.steps.iter().enumerate() {
        let on = format!(
            "{} ({})",
            clean(&machine(s.machine())),
            clean(&s.machine().chars().take(8).collect::<String>())
        );
        let n = i + 1;
        match s {
            Step::Message { session, text, .. } => {
                out += &format!("  {n}. Message session {} on {on}:\n", clean(session));
                out += &format!("       {}\n", clean(text));
            }
            Step::Interrupt { session, .. } => {
                out += &format!("  {n}. Interrupt session {} on {on}\n", clean(session))
            }
            Step::Delegate {
                repository,
                directory,
                harness,
                account,
                model,
                text,
                ..
            } => {
                out += &format!("  {n}. Start new work on {on}\n");
                out += &format!("       repository {}\n", clean(repository));
                out += &format!("       directory  {}\n", clean(directory));
                out += &format!(
                    "       harness {}, account {}, model {}\n",
                    clean(harness),
                    clean(account),
                    clean(model)
                );
                out += &format!("       prompt: {}\n", clean(text));
            }
        }
    }
    out
}
