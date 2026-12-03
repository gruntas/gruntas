//! An answer under a rule on the machine that owns the decision (the
//! assistant's D9, D12, R-AST-8): `ruleAnswer`, judged on its basis
//! (`basis::rule_answer`) against the assistant record this machine re-read
//! just before, in place of the `decide` setting, then kept as the answer
//! of an agent with the role `assistant`, sent by the designated device.
//!
//! The basis is judged inside the store's update, on the decision as it is
//! then, so an answer never lands on a decision that changed since it was
//! judged. A refusal carries the failing condition's code
//! (`BasisRefusal::code`) and names it. The first answer wins, as every
//! answer's does (`daemon::lists::Store::answer`).

use crate::daemon::lists::Store;
use gruntas_client::assistant::basis::{self, BasisRefusal, Sent, Target};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, RuleAnswerRequest};
use gruntas_client::lists::{self, Answerer, Decision, Refusal};
use gruntas_client::protocol::OriginRole;
use std::path::Path;

/// `req` from the device `from`, judged on the target `t` and answered in
/// the store kept in `dir`, for the person `user`: the decision with the
/// answer that won, or the refusal as the command answers it.
pub fn answer(dir: &Path, user: &str, t: &Target<'_>, from: &DeviceId, req: &RuleAnswerRequest) -> std::io::Result<Result<Decision, HostAnswer>> {
    let sent = Sent { from, origin: &req.origin, basis: &req.basis };
    let mut basis_refused: Option<BasisRefusal> = None;
    let done = Store::update(dir, t.now, |s| {
        let d = s.decision(&req.decision).ok_or_else(|| Refusal::UnknownDecision(lists::clean(&req.decision)))?;
        // A permission prompt (the Telegram spec, D12): never a rule's.
        if d.permission.is_some() {
            return Err(Refusal::PersonOnly);
        }
        if let Err(b) = basis::rule_answer(t, &sent, d, &req.choice) {
            let why = b.to_string();
            basis_refused = Some(b);
            return Err(Refusal::NotPermitted { why });
        }
        let by = Answerer { user: user.into(), device: from.to_string(), kind: req.origin.kind, session: None, via: None, role: Some(OriginRole::Assistant) };
        s.answer(&req.decision, &req.choice, by, t.now).cloned()
    })?;
    Ok(done.map_err(|r| match basis_refused {
        Some(b) => HostAnswer::refused(b.code(), b.to_string()),
        None => HostAnswer::refused(r.code(), r.to_string()),
    }))
}
