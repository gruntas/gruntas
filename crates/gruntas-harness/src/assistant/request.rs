//! The person's requests (the assistant's D15, R-AST-13): `/gruntas` in
//! Claude Code, or `gruntas assistant ask` on a terminal, hands the
//! person's words to the designated machine as an `assistantRequest`,
//! which runs them as a request and answers when the run ends.
//!
//! What a request asks picks its run (`kind`): "brief me" is a brief run,
//! whose output the daemon keeps as the notebook's newest brief; anything
//! else, an intent or a question about the ledger, is a request run,
//! which may propose a plan. The run's tools are the request's (`Asked`):
//! the records and the ledger read, the decisions the daemon handed it,
//! and a plan proposed, kept for the notebook; nothing a request run does
//! acts on any machine. Every call goes through the ledger like any
//! run's (`ledger::Ledgered`).
//!
//! The reply (`reply`) is the run's output, model-written and kept as the
//! notebook keeps it, with the brief's numbered decisions and the command
//! that answers them, or the proposed plan's `gruntas ok` command:
//! approving it is the person's, on a terminal.

use super::{keep, Inputs, Kept, OpenDecision, RunKind, Tools};
use crate::engine::BoxFuture;
use gruntas_client::assistant::{self, tool, AssistantRecord, Notebook, Plan, Step};
use gruntas_client::host_command::AssistantReply;
use gruntas_client::lists::{clean, DecisionState};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;

/// The run a request starts: a brief for "brief me" (or "brief"), a
/// request run for anything else.
pub fn kind(text: &str) -> RunKind {
    let words: String = text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    match words.split_whitespace().collect::<Vec<_>>()[..] {
        ["brief"] | ["brief", "me"] => RunKind::Brief,
        _ => RunKind::Request,
    }
}

/// The tools of a request run: the records and the ledger read, the
/// decisions it was handed, and one plan proposed, which the daemon stores
/// in the notebook once the run ends (`store`). Any other tool is refused:
/// a request recommends, answers and schedules nothing.
pub struct Asked {
    pub record: AssistantRecord,
    pub notebook: Notebook,
    pub decisions: Vec<OpenDecision>,
    /// The daemon's directory, where its ledger is.
    pub dir: PathBuf,
    /// The id a plan proposed gets, minted at random by the daemon so none
    /// is ever reused (D11).
    pub plan_id: String,
    proposed: Mutex<Option<Plan>>,
}

impl Asked {
    pub fn new(record: AssistantRecord, notebook: Notebook, decisions: Vec<OpenDecision>, dir: PathBuf, plan_id: String) -> Asked {
        Asked { record, notebook, decisions, dir, plan_id, proposed: Mutex::new(None) }
    }

    /// The plan the run proposed, if it did.
    pub fn proposed(&self) -> Option<Plan> {
        self.proposed.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn propose(&self, arguments: &Value) -> Result<Value, String> {
        let mut proposed = self.proposed.lock().unwrap_or_else(|p| p.into_inner());
        if proposed.is_some() {
            return Err("a request proposes one plan, and this one proposed it already".into());
        }
        let steps: Vec<Step> = serde_json::from_value(arguments.get("steps").cloned().unwrap_or(Value::Null)).map_err(|e| format!("a plan is {{\"steps\": [...]}}, each a message, an interrupt or a delegate: {e}"))?;
        let plan = Plan { id: self.plan_id.clone(), steps, proposed_at: jiff::Timestamp::now().to_string() };
        plan.check().map_err(|r| r.to_string())?;
        let id = plan.id.clone();
        *proposed = Some(plan);
        Ok(json!({ "plan": id, "approve": format!("gruntas ok {id}") }))
    }
}

/// How long past its 30 minutes a proposal is kept before `store` drops
/// it: `record`, by which an approval is judged, may be as old as a
/// request (10 minutes), and the approving device's clock may differ.
const KEPT_PAST: i64 = 10 * 60 + assistant::CLOCK_SKEW_SECONDS;

/// `plan`, proposed by a request's run, stored in `notebook` at `at`: the
/// proposals that lapsed first dropped (D3: 30 minutes after they were
/// proposed, unless `record` approved them; kept `KEPT_PAST` longer, so one
/// approved since `record` was read is not dropped), and a plan by an id
/// the notebook or `record` already holds never stored over it.
pub fn store(notebook: &mut Notebook, record: &AssistantRecord, plan: Option<&Plan>, at: jiff::Timestamp) {
    let approved = |id: &str| record.plans.iter().any(|a| a.plan == id);
    let live = |p: &Plan| p.proposed_at.parse::<jiff::Timestamp>().ok().and_then(|t| t.checked_add(jiff::SignedDuration::from_secs(assistant::PLAN_SECONDS + KEPT_PAST)).ok()).is_some_and(|until| at <= until);
    notebook.plans.retain(|p| live(p) || approved(&p.id));
    if let Some(p) = plan.filter(|p| !approved(&p.id) && !notebook.plans.iter().any(|q| q.id == p.id)) {
        notebook.plans.push(p.clone());
    }
}

impl Tools for Asked {
    fn call<'a>(&'a self, name: &'a str, arguments: &'a Value) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match name {
                tool::RECORDS => Ok(json!({ "assistantRecord": self.record, "notebook": self.notebook })),
                tool::DECISIONS => Ok(json!({ "decisions": self.decisions })),
                tool::LEDGER => {
                    let page = arguments.get("page").and_then(Value::as_str).map(String::from);
                    let ledger = super::ledger::Ledger::read(&self.dir).map_err(|e| format!("the ledger could not be read: {e}"))?;
                    ledger.page(page.as_deref(), jiff::Timestamp::now()).map(|p| json!(p))
                }
                tool::PROPOSE_PLAN => self.propose(arguments),
                other => Err(format!("{other} is not one of a request run's tools: a request reads, briefs and proposes plans")),
            }
        })
    }
}

/// The reply to a request whose run of `kind` ended with `output`, kept as
/// the daemon keeps it (`keep`) in `notebook`: a brief there under
/// `brief_id`, or the reply text. `proposed` is the plan the run proposed,
/// named only once `store` kept it in `notebook`.
pub fn reply(kind: RunKind, inputs: &Inputs, output: &str, brief_id: &str, at: &str, notebook: &mut Notebook, proposed: Option<&Plan>) -> AssistantReply {
    let proposed = proposed.filter(|p| notebook.plans.iter().any(|q| q == *p));
    match keep(kind, inputs, output, brief_id, at, notebook) {
        Kept::Brief(b) => {
            let mut text = b.text.clone();
            let open: Vec<&OpenDecision> = inputs.decisions.iter().filter(|d| d.decision.state == DecisionState::Open).collect();
            if !open.is_empty() {
                text += "\n";
                for (item, d) in b.decisions.iter().zip(open) {
                    let options = d.decision.options.iter().map(|o| format!("{} {}", clean(&o.id), clean(&o.label))).collect::<Vec<_>>().join(" · ");
                    let mine = d.decision.recommendation.as_ref().map(|r| format!(" (the agent recommends {})", clean(&r.option))).unwrap_or_default();
                    text += &format!("\n{}. {} — {options}{mine}", item.number, clean(&d.decision.question));
                }
                text += &format!("\n\nAnswer them in one line on a terminal: gruntas decide --brief {} <option|-…>", b.id);
            }
            AssistantReply { text, plan: None, brief: Some(b.id) }
        }
        Kept::Reply(text) => match proposed {
            Some(p) => AssistantReply { text: format!("{text}\n\nPlan {id}, {n} step{s}: approve it on a terminal with `gruntas ok {id}`.", id = p.id, n = p.steps.len(), s = if p.steps.len() == 1 { "" } else { "s" }), plan: Some(p.id.clone()), brief: None },
            None => AssistantReply { text, plan: None, brief: None },
        },
        Kept::Nothing => AssistantReply { text: output.to_string(), plan: proposed.map(|p| p.id.clone()), brief: None },
    }
}

/// The text of the request a run is handed: the person's words, cleaned.
pub fn words(text: &str) -> String {
    clean(text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_me_is_a_brief_and_anything_else_a_request() {
        for t in ["brief me", "Brief me.", "  BRIEF ", "brief me!"] {
            assert_eq!(kind(t), RunKind::Brief, "{t}");
        }
        for t in ["billing ships today, the rest waits", "what did you answer overnight?", "brief me on billing"] {
            assert_eq!(kind(t), RunKind::Request, "{t}");
        }
        // The tools a request run answers are the assistant's own.
        assert!([tool::RECORDS, tool::DECISIONS, tool::LEDGER, tool::PROPOSE_PLAN].iter().all(|t| gruntas_client::assistant::TOOLS.contains(t)));
    }

    fn plan(id: &str, at: &str) -> Plan {
        Plan { id: id.into(), steps: vec![Step::Interrupt { machine: "00".repeat(16), session: "01a0ec7b-0000-7000-8000-0000000000b2".into() }], proposed_at: at.into() }
    }

    #[test]
    fn store_drops_lapsed_proposals_keeps_approved_ones_and_never_overwrites() {
        let at: jiff::Timestamp = "2026-11-29T12:00:00Z".parse().unwrap();
        let mut n = Notebook { plans: vec![plan("old", "2026-11-29T11:00:00Z"), plan("approved", "2026-11-29T11:00:00Z"), plan("recent", "2026-11-29T11:25:00Z")], ..Notebook::default() };
        let record = AssistantRecord { plans: vec![gruntas_client::assistant::ApprovedPlan { plan: "approved".into(), steps: Vec::new(), approved_at: "2026-11-29T11:01:00Z".into(), epoch: 1, device: "00".repeat(16) }], ..AssistantRecord::default() };
        let mut same = plan("recent", "2026-11-29T11:59:00Z");
        same.steps.clear();
        store(&mut n, &record, Some(&same), at);
        assert_eq!(n.plans.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["approved", "recent"]);
        assert_eq!(n.plans[1].steps.len(), 1, "a plan by an id already held is not stored over it");
        store(&mut n, &record, Some(&plan("plan-1", "2026-11-29T12:00:00Z")), at);
        assert_eq!(n.plans.last().map(|p| p.id.as_str()), Some("plan-1"));
        store(&mut n, &record, Some(&plan("approved", "2026-11-29T12:00:00Z")), at);
        assert_eq!(n.plans.iter().filter(|p| p.id == "approved").count(), 1);
    }

    #[tokio::test]
    async fn a_request_run_proposes_one_plan_and_reads_nothing_else_than_its_tools() {
        let dir = std::env::temp_dir().join(format!("gruntas-as15-asked-{}", std::process::id()));
        let asked = Asked::new(AssistantRecord::default(), Notebook::default(), Vec::new(), dir, "plan-ab12".into());
        let steps = json!({ "steps": [{ "type": "interrupt", "machine": "00".repeat(16), "session": "01a0ec7b-0000-7000-8000-0000000000b2" }] });
        assert_eq!(asked.call(tool::PROPOSE_PLAN, &steps).await.unwrap()["approve"], "gruntas ok plan-ab12");
        assert!(asked.call(tool::PROPOSE_PLAN, &steps).await.unwrap_err().contains("one plan"));
        assert!(asked.call(tool::PROPOSE_PLAN, &json!({ "steps": [] })).await.is_err());
        for t in [tool::ANSWER, tool::RECOMMEND, tool::FOLLOW_UP, tool::PROPOSE_RULE] {
            assert!(asked.call(t, &json!({})).await.is_err(), "{t}");
        }
        assert_eq!(asked.proposed().map(|p| p.id), Some("plan-ab12".into()));
    }
}
