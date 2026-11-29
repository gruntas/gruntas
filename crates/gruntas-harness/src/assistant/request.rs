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
use gruntas_client::assistant::{tool, AssistantRecord, Notebook, Plan, Step};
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
/// decisions it was handed, and plans proposed, which the daemon stores in
/// the notebook once the run ends. Any other tool is refused: a request
/// recommends, answers and schedules nothing.
pub struct Asked {
    pub record: AssistantRecord,
    pub notebook: Notebook,
    pub decisions: Vec<OpenDecision>,
    /// The daemon's directory, where its ledger is.
    pub dir: PathBuf,
    /// The plan ids are minted from this, never reused (D11).
    pub minted: String,
    proposed: Mutex<Vec<Plan>>,
}

impl Asked {
    pub fn new(record: AssistantRecord, notebook: Notebook, decisions: Vec<OpenDecision>, dir: PathBuf, minted: String) -> Asked {
        Asked { record, notebook, decisions, dir, minted, proposed: Mutex::new(Vec::new()) }
    }

    /// The plans the run proposed, in order.
    pub fn proposed(&self) -> Vec<Plan> {
        self.proposed.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn propose(&self, arguments: &Value) -> Result<Value, String> {
        let steps: Vec<Step> = serde_json::from_value(arguments.get("steps").cloned().unwrap_or(Value::Null)).map_err(|e| format!("a plan is {{\"steps\": [...]}}, each a message, an interrupt or a delegate: {e}"))?;
        let mut proposed = self.proposed.lock().unwrap_or_else(|p| p.into_inner());
        let id = format!("{}-{}", self.minted, proposed.len() + 1);
        let plan = Plan { id: id.clone(), steps, proposed_at: jiff::Timestamp::now().to_string() };
        plan.check().map_err(|r| r.to_string())?;
        proposed.push(plan);
        Ok(json!({ "plan": id, "approve": format!("gruntas ok {id}") }))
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
/// if any, already stored in `notebook` by the caller.
pub fn reply(kind: RunKind, inputs: &Inputs, output: &str, brief_id: &str, at: &str, notebook: &mut Notebook, proposed: Option<&Plan>) -> AssistantReply {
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
}
