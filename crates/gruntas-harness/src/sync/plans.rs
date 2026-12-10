//! Plans on the daemons (the assistant's D11, D12, D14): the target's
//! judgement of each `planStep`, and the designated daemon sending an
//! approved plan's steps.
//!
//! **On the target** (`judge`): the basis check (`basis::plan_step`) with
//! the assistant record re-read before it judges: the designated device
//! under the current epoch and an unlapsed lease, this machine in reach,
//! the step's hash in a plan approved under the current epoch, unexpired,
//! naming this machine. Only then the step's own conditions (`fit`: a
//! delegation's directory, clone and account here), the day's cap on plan
//! messages to the session (10, counted here), and the claim: the step's
//! hash recorded as used, on disk and synced before the step runs, so a
//! step runs at most once here, across restarts too (`Kept`). A refusal
//! names its condition by code. A valid basis takes the place of the
//! `steer` setting for these steps only.
//!
//! **On the designated machine** (`carry_out`): each step of an approved
//! plan sent as its own `planStep` to the machine it names, in order,
//! checking before each that the plan is still in force, so a `move` or an
//! `off` stops a plan in flight; the targets refuse it either way.

use gruntas_client::assistant::basis::{self, Basis, BasisRefusal, Cites, Sent, Target};
use gruntas_client::assistant::{Plan, Step};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, HostCommand, PlanStepRequest};
use gruntas_client::protocol::{Origin, OriginKind, OriginRole};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Plan messages one session takes in a day (D14), counted by its machine.
pub const MESSAGES_PER_DAY: u32 = 10;

/// How long a used step's hash is kept: long past any approval it could
/// pass under (30 minutes, D11), and past the notebook keeping its plan.
pub const KEEP_USED_DAYS: i64 = 7;

/// The code a step refused over the day's cap carries.
pub const CAP: &str = "plan_message_cap";
/// The code a step carries when this machine could not record it as used:
/// it is not run.
pub const NOT_RECORDED: &str = "step_not_recorded";

/// The file the used steps and the day's counts are kept in.
pub const FILE: &str = "plan-steps.json";

/// The directory the assistant's own state on this machine is kept in,
/// beside the `sessions` directory: `<gruntas home>/assistant`.
pub fn dir(sessions: &Path) -> PathBuf {
    sessions.parent().unwrap_or(sessions).join("assistant")
}

/// What a target keeps of plan steps: every step's hash it ran (with when),
/// and the day's plan messages per session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    #[serde(default)]
    pub used: BTreeMap<String, String>,
    /// This machine's local date the counts are for, `YYYY-MM-DD`.
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub messages: BTreeMap<String, u32>,
}

/// One claim's outcome.
enum Claim {
    New,
    Used,
    Capped,
    Failed(String),
}

/// One claimer at a time in this process; the file lock holds the others.
static CLAIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The step `hash` claimed in `dir` at `now` (local `day`): `Used` if it
/// ran here before; for a message to `session`, `Capped` when the session
/// had its day's `MESSAGES_PER_DAY`; else recorded, synced, `New`. A file
/// that does not read fails the claim: forgetting it would let every step
/// run again.
fn claim(dir: &Path, hash: &str, session: Option<&str>, day: &str, now: jiff::Timestamp) -> Claim {
    let _one = CLAIMING.lock().unwrap_or_else(|e| e.into_inner());
    let go = || -> Result<Claim, String> {
        gruntas_api::home::make(dir).map_err(|e| e.to_string())?;
        let lock = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(dir.join(format!("{FILE}.lock")))
                .map_err(|e| e.to_string())?
        };
        lock.lock().map_err(|e| e.to_string())?;
        let mut kept = load(dir)?;
        if kept.used.contains_key(hash) {
            return Ok(Claim::Used);
        }
        if kept.day != day {
            kept.day = day.to_string();
            kept.messages.clear();
        }
        if let Some(s) = session {
            let n = kept.messages.entry(s.to_string()).or_default();
            if *n >= MESSAGES_PER_DAY {
                return Ok(Claim::Capped);
            }
            *n += 1;
        }
        let oldest = now
            .checked_sub(jiff::SignedDuration::from_hours(24 * KEEP_USED_DAYS))
            .unwrap_or(now);
        kept.used
            .retain(|_, at| at.parse::<jiff::Timestamp>().is_ok_and(|at| at >= oldest));
        kept.used.insert(hash.to_string(), now.to_string());
        let raw = serde_json::to_vec(&kept).map_err(|e| e.to_string())?;
        crate::daemon::registry::write_private_synced(dir, FILE, &raw)
            .map_err(|e| e.to_string())?;
        Ok(Claim::New)
    };
    go().unwrap_or_else(Claim::Failed)
}

/// `key` recorded as used in `dir` at `now`, kept as a step's hash is (for
/// `KEEP_USED_DAYS`, synced before the act it guards): whether it was new.
/// No plan message is counted. An act on the chat's word claims its own
/// key this way (`super::acts`), so a second delivery of it never acts.
pub(crate) fn once(dir: &Path, key: &str, now: jiff::Timestamp) -> Result<bool, String> {
    let day = now
        .to_zoned(jiff::tz::TimeZone::system())
        .date()
        .to_string();
    match claim(dir, key, None, &day, now) {
        Claim::New => Ok(true),
        Claim::Used | Claim::Capped => Ok(false),
        Claim::Failed(why) => Err(why),
    }
}

/// What `dir` keeps: none yet is nothing kept; a file that does not read
/// is an error, never nothing.
fn load(dir: &Path) -> Result<Kept, String> {
    match std::fs::read(dir.join(FILE)) {
        Ok(raw) => {
            serde_json::from_slice::<Kept>(&raw).map_err(|e| format!("{FILE} does not read: {e}"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(e.to_string()),
    }
}

/// The `planStep` `req` from the device `from`, judged on the target `t`
/// (its record re-read just before), its used steps kept in `dir`. `fit`
/// is the step's own conditions on this machine, asked once the basis
/// holds and the step is not one run here before (so a replay is named as
/// one), and before the claim: a step refused for them is not used up.
/// `Ok` is the step's hash, claimed: run it.
pub fn judge(
    t: &Target<'_>,
    from: &DeviceId,
    req: &PlanStepRequest,
    dir: &Path,
    fit: &mut dyn FnMut(&Step) -> Result<(), HostAnswer>,
) -> Result<String, HostAnswer> {
    let sent = Sent {
        from,
        origin: &req.origin,
        basis: &req.basis,
    };
    let day = t
        .now
        .to_zoned(jiff::tz::TimeZone::system())
        .date()
        .to_string();
    let session = match &req.step {
        Step::Message { session, .. } => Some(session.as_str()),
        _ => None,
    };
    let mut other: Option<HostAnswer> = None;
    let not_recorded = |why: String| {
        HostAnswer::refused(
            NOT_RECORDED,
            format!("this machine could not record the step as run, so it did not run it: {why}"),
        )
    };
    let judged = basis::plan_step(t, &sent, &req.step, &mut |hash| {
        match load(dir) {
            Ok(kept) if kept.used.contains_key(hash) => return false,
            Ok(_) => {}
            Err(why) => {
                other = Some(not_recorded(why));
                return false;
            }
        }
        if let Err(refused) = fit(&req.step) {
            other = Some(refused);
            return false;
        }
        match claim(dir, hash, session, &day, t.now) {
            Claim::New => true,
            Claim::Used => false,
            Claim::Capped => {
                other = Some(HostAnswer::refused(
                    CAP,
                    format!(
                        "session {} had its {MESSAGES_PER_DAY} plan messages today, the most one session takes in a day",
                        session.unwrap_or_default()
                    ),
                ));
                false
            }
            Claim::Failed(why) => {
                other = Some(not_recorded(why));
                false
            }
        }
    });
    match (judged, other) {
        (Ok(hash), _) => Ok(hash),
        (Err(BasisRefusal::Used), Some(refused)) => Err(refused),
        (Err(r), _) => Err(HostAnswer::refused(r.code(), r.to_string())),
    }
}

/// The origin the assistant's steps carry (D12): an agent's, the role
/// assistant, nothing of its own beside.
pub fn origin() -> Origin {
    Origin {
        kind: OriginKind::Agent,
        session_id: None,
        device: None,
        attendance: None,
        via: None,
        role: Some(OriginRole::Assistant),
    }
}

/// A machine's answer to a command, or why it gave none (`(code,
/// message)`, as `super::god::ask` says it).
pub type Answered = Result<HostAnswer, (String, String)>;

/// What came of one step `carry_out` sent.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSent {
    pub index: u32,
    /// The target's answer, or why it was not asked or did not answer
    /// (`(code, message)`).
    pub answer: Answered,
}

/// The approved `plan` carried out from the designated machine under
/// `epoch` (D11): each step sent as its own `planStep` to the machine it
/// names, in order, by `send`. Before each, `in_force` is asked (the
/// record re-read): when the plan no longer is, after a `move` or an `off`
/// say, the rest is not sent. Every step is tried, a refusal of one
/// stopping none of the others.
pub fn carry_out(
    plan: &Plan,
    epoch: u64,
    in_force: &mut dyn FnMut() -> bool,
    send: &mut dyn FnMut(&DeviceId, HostCommand) -> Answered,
) -> Vec<StepSent> {
    let mut out = Vec::new();
    for (i, step) in plan.steps.iter().enumerate() {
        let index = i as u32;
        if !in_force() {
            break;
        }
        let answer = match DeviceId::parse(step.machine()) {
            None => Err((
                "bad_step".to_string(),
                format!("step {} names no machine", i + 1),
            )),
            Some(to) => {
                let basis = Basis {
                    epoch,
                    cites: Cites::Step {
                        plan: plan.id.clone(),
                        index,
                    },
                };
                send(
                    &to,
                    HostCommand::PlanStep(PlanStepRequest {
                        step: step.clone(),
                        origin: origin(),
                        basis,
                    }),
                )
            }
        };
        out.push(StepSent { index, answer });
    }
    out
}
