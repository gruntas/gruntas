//! `gruntas rules` (the assistant's D8, D15, R-AST-7): the person's rules,
//! the assistant's standing answers, and what Gruntas proposes.
//!
//! - `rules`: every rule in the assistant record and every proposal in the
//!   notebook no rule covers yet, each with its fields (project, kind, list
//!   key, option labels, answer) as well as its statement, which is the
//!   run's words: what a rule answers is its fields, never its statement.
//! - `rules accept <proposal> [list]`: the proposal written into the
//!   assistant record as a rule, signed by this device, after a yes;
//!   `list` narrows it to one list's decisions, the person's choice alone.
//! - `rules delete <rule>`: the rule taken out, after a yes.
//!
//! Accepting and deleting need a person at a terminal, as `config set
//! steer` does: an agent's shell has none to answer on, so no agent makes
//! or widens a rule, and nothing a run read does either. When the
//! designated machine is offline the record is still written; the
//! assistant follows it when it is back.

use super::Ctx;
use super::synced::{Keys, current, keys, signed};
use crate::output::Format;
use gruntas_api::{Client, Error, fail};
use gruntas_client::assistant::{
    AssistantRecord, MAX_RULES, Notebook, RecordKind, Rule, RuleProposal,
};
use gruntas_client::lists::clean;
use gruntas_harness::assistant::rules::open_proposals;
use gruntas_harness::sync::records::{Keeper, Problem, Reader, Registry};
use serde_json::json;

/// What every subcommand reads with: this machine's keys, the person, and
/// the registry as this device calls it.
struct Held {
    k: Keys,
    person: String,
    api: Client,
    keeper: Keeper,
}

impl Held {
    fn load(ctx: &Ctx, sealing: bool) -> Result<Held, Error> {
        // Before anything is sealed, the device list brought up to date.
        if sealing {
            current(ctx)?;
        }
        let k = keys(ctx)?;
        let api = signed(ctx, &k, "gruntas rules")?;
        let person = api.user_id()?;
        let mut held = Held {
            keeper: Keeper::new(k.device, None),
            k,
            person,
            api,
        };
        let reader = Reader {
            person: &held.person,
            keys: &held.k.user,
            chain: &held.k.chain,
        };
        // A notebook that does not read only hides the proposals.
        if let Some(p) = held
            .keeper
            .refresh(&Registry(&held.api), &reader)
            .into_iter()
            .find(|p| {
                !matches!(
                    p,
                    Problem::Refused {
                        kind: RecordKind::Notebook,
                        ..
                    }
                )
            })
        {
            return Err(fail(
                &p.code(),
                format!("the assistant's records could not be read: {p}"),
            ));
        }
        Ok(held)
    }

    fn record(&self) -> AssistantRecord {
        self.keeper
            .assistant()
            .map(|o| o.record.clone())
            .unwrap_or_default()
    }

    fn notebook(&self) -> Notebook {
        self.keeper
            .notebook()
            .map(|o| o.record.clone())
            .unwrap_or_default()
    }

    /// The record changed by `change` and written, signed by this device.
    fn write(&mut self, change: impl FnMut(&mut AssistantRecord)) -> Result<u64, Error> {
        let signing = self.k.signing()?;
        let reader = Reader {
            person: &self.person,
            keys: &self.k.user,
            chain: &self.k.chain,
        };
        self.keeper
            .update_assistant(&Registry(&self.api), &reader, &signing, change)
            .map_err(|p| {
                fail(
                    &p.code(),
                    format!("the assistant record was not written: {p}"),
                )
            })
    }
}

/// `gruntas rules`.
pub(super) fn list(ctx: &mut Ctx) -> Result<(), Error> {
    let held = Held::load(ctx, false)?;
    let (record, notebook) = (held.record(), held.notebook());
    let proposals = open_proposals(&notebook, &record);
    if ctx.format != Format::Human {
        let data = json!({ "rules": record.rules, "proposals": proposals });
        return super::sessions::emit_data(
            ctx,
            data,
            format!("{} rules, {} proposed", record.rules.len(), proposals.len()),
        );
    }
    let mut out = String::new();
    if record.rules.is_empty() && proposals.is_empty() {
        out.push_str("No rules yet. After you answer two decisions of the same project, kind and options the same way, Gruntas proposes one here.\n");
    }
    for r in &record.rules {
        out.push_str(&rule_lines(r));
        out.push('\n');
    }
    for p in &proposals {
        out.push_str(&proposal_lines(p));
        out.push('\n');
    }
    let _ = write!(
        ctx.io.stdout,
        "{}",
        out.trim_end_matches('\n').to_string() + "\n"
    );
    Ok(())
}

/// `gruntas rules accept <proposal> [list]`.
pub(super) fn accept(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (id, list) = match args {
        [id] => (id.trim(), None),
        [id, list] => (id.trim(), Some(list.trim().to_string())),
        _ => {
            return Err(fail(
                "missing_argument",
                "pass the proposal, and a list's key to narrow it to: `gruntas rules accept <proposal> [list]`",
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "`gruntas rules accept` makes a standing answer Gruntas gives in your name",
        false,
    )?;
    let mut held = Held::load(ctx, true)?;
    let (record, notebook) = (held.record(), held.notebook());
    let Some(p) = open_proposals(&notebook, &record)
        .into_iter()
        .find(|p| p.id == id)
        .cloned()
    else {
        return Err(fail(
            "proposal_unknown",
            format!(
                "no open proposal {:?} — `gruntas rules` lists them",
                clean(id)
            ),
        ));
    };
    let mut rule = Rule {
        id: format!(
            "r{}",
            gruntas_client::e2e::hex(&gruntas_client::e2e::random::<4>())
        ),
        project: p.project.clone(),
        kind: p.kind.clone(),
        list,
        labels: p.labels.clone(),
        answer: p.answer.clone(),
        statement: clean(&p.statement),
        accepted_at: jiff::Timestamp::now().to_string(),
    };
    rule.check().map_err(|r| fail(r.code(), r.to_string()))?;
    if record.rules.len() >= MAX_RULES {
        return Err(fail(
            "over_cap",
            format!(
                "you have {MAX_RULES} rules, the most the assistant record holds — delete one first"
            ),
        ));
    }
    let _ = writeln!(ctx.io.stderr, "{}", rule_lines(&rule).trim_end());
    let _ = writeln!(
        ctx.io.stderr,
        "Gruntas will answer such decisions with {:?} in your name, when they are marked reversible.",
        clean(&rule.answer)
    );
    if !matches!(
        super::chain::ask_key(ctx, "Accept this rule? [y/N]", &[]).as_str(),
        "y" | "yes"
    ) {
        return Err(fail(
            "selection_cancelled",
            "not accepted, so nothing was changed",
        ));
    }
    let mut taken = None;
    held.write(|rec| {
        // Once only: a proposal accepted meanwhile on another terminal
        // keeps the rule written there.
        let same = rec.rules.iter().find(|r| {
            r.project == rule.project
                && r.kind == rule.kind
                && r.labels == rule.labels
                && r.list == rule.list
        });
        taken = same.map(|r| r.id.clone());
        if taken.is_none() {
            rec.rules.push(rule.clone());
        }
    })?;
    if let Some(id) = taken {
        rule.id = id;
    }
    let summary = format!("Rule {} accepted: {}", rule.id, clean(&rule.statement));
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "rule": rule }), summary)
}

/// `gruntas rules delete <rule>`.
pub(super) fn delete(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [id] = args else {
        return Err(fail(
            "missing_argument",
            "pass the rule: `gruntas rules delete <rule>`",
        ));
    };
    let id = id.trim();
    super::chain::need_person(
        ctx,
        "`gruntas rules delete` changes the standing answers Gruntas gives in your name",
        false,
    )?;
    let mut held = Held::load(ctx, true)?;
    let Some(rule) = held.record().rule(id).cloned() else {
        return Err(fail(
            "rule_unknown",
            format!("no rule {:?} — `gruntas rules` lists them", clean(id)),
        ));
    };
    let _ = writeln!(ctx.io.stderr, "{}", rule_lines(&rule).trim_end());
    if !matches!(
        super::chain::ask_key(ctx, "Delete this rule? [y/N]", &[]).as_str(),
        "y" | "yes"
    ) {
        return Err(fail(
            "selection_cancelled",
            "not confirmed, so nothing was changed",
        ));
    }
    held.write(|rec| rec.rules.retain(|r| r.id != rule.id))?;
    let summary = format!("Rule {} deleted: Gruntas no longer answers by it", rule.id);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "deleted": rule.id }), summary)
}

/// A rule's lines: its statement, then the fields that decide what it
/// answers.
fn rule_lines(r: &Rule) -> String {
    format!(
        "rule {}: {}\n{}  accepted {}\n",
        clean(&r.id),
        clean(&r.statement),
        fields(&r.project, &r.kind, r.list.as_deref(), &r.labels, &r.answer),
        clean(&r.accepted_at)
    )
}

fn proposal_lines(p: &RuleProposal) -> String {
    format!(
        "proposed {}: {}\n{}  learned from decisions {}\n  accept: gruntas rules accept {} [list]\n",
        clean(&p.id),
        clean(&p.statement),
        fields(&p.project, &p.kind, None, &p.labels, &p.answer),
        p.from
            .iter()
            .map(|d| clean(d))
            .collect::<Vec<_>>()
            .join(", "),
        clean(&p.id)
    )
}

fn fields(
    project: &str,
    kind: &str,
    list: Option<&str>,
    labels: &[String],
    answer: &str,
) -> String {
    format!(
        "  project {}\n  kind {}\n  list {}\n  options {}\n  answers {}\n",
        clean(project),
        clean(kind),
        list.map_or_else(|| "any".to_string(), clean),
        labels
            .iter()
            .map(|l| format!("{:?}", clean(l)))
            .collect::<Vec<_>>()
            .join(", "),
        format_args!("{:?}", clean(answer)),
    )
}
