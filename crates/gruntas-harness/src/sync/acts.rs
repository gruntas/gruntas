//! Gruntas's acts on the chat's word, on the machine they act on (the
//! chat-first Telegram spec, D3, D4, D6, D14, D25, R-TC-5, R-TC-10): a
//! `planStep` (a message or an interrupt) or a `ruleAnswer` whose basis
//! cites the chat message the person wrote to Gruntas.
//!
//! Judged here, in order, never on what the command or the run says:
//!
//! 1. the basis (`basis::chat_act`): this machine's `assistant` setting,
//!    the sender the designated device under the current epoch (the
//!    record re-read just before), this machine in the designation's
//!    reach; no lease, rule or plan;
//! 2. this machine's `remote` level, as the person's own act from the chat
//!    (`ChatAct::admit`): `steer` for a message or an interrupt, `answer`
//!    for an answer, refused in words naming the command that raises it;
//! 3. for an answer: the decision is one of this machine's, no permission
//!    prompt (Deny is the person's tap, Allow their Face ID, D4), and
//!    marked reversible. One that is not is rung again with its Face ID
//!    button (the ring's own, as `rings` sends it) and refused
//!    `needs_face_id`, saying so.
//!
//! Each act is claimed once (`plans::once`, its key the sender, the chat
//! message and the act), recorded and synced before it is carried out, so
//! a second delivery of it, or the same act asked again for the same chat
//! message, never acts twice; a step's machine must be this one.
//!
//! Then carried out as the person's act, `via: telegram`
//! (`ChatAct::origin`): a message or an interrupt by the path a steer of
//! its session takes (the `steer` setting does not apply to it, D6); an
//! answer kept with the person as its answerer, this machine's record of
//! the designated device that sent it. Each act is said in host.log with
//! the chat message's id (D25); the designated machine's ledger has it too.

use crate::daemon::lists::Store;
use gruntas_client::assistant::basis::{self, Basis, Cites, Sent, Target};
use gruntas_client::chat::{Act, ChatAct, ChatRefusal, VIA};
use gruntas_client::e2e::DeviceId;
use gruntas_client::host_command::{HostAnswer, HostCommand};
use gruntas_client::lists::{self, Answerer, Choice, Refusal};
use gruntas_client::protocol::{Origin, OriginKind};
use gruntas_client::remote::Remote;
use std::path::Path;

use super::god::inbox::Steer;

/// The code an answer to a decision not marked reversible is refused with.
pub const NEEDS_FACE_ID: &str = "needs_face_id";

/// Whether `command` is one of Gruntas's acts on the chat's word: a plan
/// step or a rule answer citing a chat message.
pub fn is_chat_act(command: &HostCommand) -> bool {
    match command {
        HostCommand::PlanStep(p) => matches!(p.basis.cites, Cites::Chat { .. }),
        HostCommand::RuleAnswer(r) => matches!(r.basis.cites, Cites::Chat { .. }),
        _ => false,
    }
}

/// This machine as it judges a chat act.
pub struct Here<'a> {
    /// The assistant record re-read now, this machine, its `assistant`
    /// setting and clock.
    pub target: &'a Target<'a>,
    /// This machine's `remote` level.
    pub remote: Remote,
    /// This machine's name as the chat shows it.
    pub name: &'a str,
    /// The daemon's directory: its lists and its rings.
    pub dir: &'a Path,
    /// The person, as the registry names them.
    pub user: &'a str,
    /// Where the acts done here are kept (`plans::dir`), each claimed once.
    pub used: &'a Path,
    /// Whether a session here can be steered (`god::run::target`): asked
    /// before an act on it is claimed, so one refused for it is not used up.
    pub steerable: &'a dyn Fn(&str) -> Result<(), HostAnswer>,
}

/// The code an act done here before is refused with.
pub const USED: &str = "chat_act_used";

/// The act `command` asks, from the device `from` (as the command opened),
/// judged and carried out on `h`; `id` is the command's, which a steer is
/// delivered under. `deliver` gives a session its steer (`god::deliver`).
pub fn act(
    h: &Here<'_>,
    from: &DeviceId,
    id: &str,
    command: HostCommand,
    deliver: &dyn Fn(&str, &Steer) -> HostAnswer,
) -> HostAnswer {
    let (message, what) = described(&command);
    let answer = carried(h, from, id, command, deliver);
    // Every act here and every refusal, its basis's too, names its chat message (D25).
    let outcome = match &answer {
        HostAnswer::Refused { code, .. } => format!("refused {code}"),
        _ => "done".into(),
    };
    eprintln!(
        "gruntas: chat message {message}: Gruntas's {what} on this machine, via {VIA}, sent by {from}: {outcome}"
    );
    answer
}

/// The chat message a command cites, and what it asks, for host.log: its
/// kind and target, never its text.
fn described(command: &HostCommand) -> (i64, String) {
    use gruntas_client::assistant::Step;
    let cited = |b: &Basis| match b.cites {
        Cites::Chat { message } => message,
        _ => 0,
    };
    match command {
        HostCommand::PlanStep(p) => (
            cited(&p.basis),
            match &p.step {
                Step::Message { session, .. } => {
                    format!("message to session {}", lists::clean(session))
                }
                Step::Interrupt { session, .. } => {
                    format!("interrupt of session {}", lists::clean(session))
                }
                Step::Delegate { .. } => "delegation".into(),
            },
        ),
        HostCommand::RuleAnswer(r) => (
            cited(&r.basis),
            format!(
                "answer {:?} to decision {}",
                r.choice,
                lists::clean(&r.decision)
            ),
        ),
        _ => (0, "act".into()),
    }
}

fn carried(
    h: &Here<'_>,
    from: &DeviceId,
    id: &str,
    command: HostCommand,
    deliver: &dyn Fn(&str, &Steer) -> HostAnswer,
) -> HostAnswer {
    use gruntas_client::assistant::Step;
    let me = h.target.machine.to_string();
    let (act, origin, basis): (Act, Origin, Basis) = match command {
        HostCommand::PlanStep(p) => match p.step {
            Step::Message { machine, .. } | Step::Interrupt { machine, .. }
                if !machine.eq_ignore_ascii_case(&me) =>
            {
                return HostAnswer::refused(
                    "step_not_here",
                    format!("{} took nothing: the act names another machine", h.name),
                );
            }
            Step::Message { session, text, .. } => {
                (Act::Message { session, text }, p.origin, p.basis)
            }
            Step::Interrupt { session, .. } => (Act::Interrupt { session }, p.origin, p.basis),
            Step::Delegate { .. } => {
                return HostAnswer::refused(
                    "bad_command",
                    "new work is delegated only by a plan the person approved",
                );
            }
        },
        HostCommand::RuleAnswer(r) => (
            Act::Answer {
                decision: r.decision,
                choice: r.choice,
            },
            r.origin,
            r.basis,
        ),
        _ => return HostAnswer::refused("bad_command", "not an act on the chat's word"),
    };
    let message = match basis::chat_act(
        h.target,
        &Sent {
            from,
            origin: &origin,
            basis: &basis,
        },
    ) {
        Ok(m) => m,
        Err(r) => return HostAnswer::refused(r.code(), format!("{} took nothing: {r}", h.name)),
    };
    judged(h, from, id, &ChatAct { message, act }, deliver)
}

/// The key an act is claimed once by: the sender, the chat message and
/// the act itself.
fn key(from: &DeviceId, chat: &ChatAct) -> String {
    use sha2::Digest;
    let act = serde_json::to_vec(&chat.act).unwrap_or_default();
    let h = sha2::Sha256::new()
        .chain_update(from.to_string().as_bytes())
        .chain_update([0])
        .chain_update(chat.message.to_be_bytes())
        .chain_update(&act)
        .finalize();
    format!("chat:{}", gruntas_client::e2e::hex(&h))
}

/// `key` claimed in `h.used`: `None` when new, else the refusal.
fn claimed(h: &Here<'_>, key: &str) -> Option<HostAnswer> {
    match super::plans::once(h.used, key, h.target.now) {
        Ok(true) => None,
        Ok(false) => Some(HostAnswer::refused(
            USED,
            format!(
                "{} was asked this already for that chat message, so it did nothing more: its first answer said what came of it",
                h.name
            ),
        )),
        Err(why) => Some(HostAnswer::refused(
            super::plans::NOT_RECORDED,
            format!(
                "{} could not record the act, so it did not do it: {why}",
                h.name
            ),
        )),
    }
}

/// `chat`, its basis passed, judged on `h`'s `remote` level and carried out.
fn judged(
    h: &Here<'_>,
    from: &DeviceId,
    id: &str,
    chat: &ChatAct,
    deliver: &dyn Fn(&str, &Steer) -> HostAnswer,
) -> HostAnswer {
    // The level first, whatever the decision says: refused above it.
    if let Err(r) = chat.admit(h.remote, h.name, true) {
        return HostAnswer::refused(r.code(), r.to_string());
    }
    let (person, at, key) = (ChatAct::origin(), h.target.now.to_string(), key(from, chat));
    match &chat.act {
        Act::Message { session, text } => (h.steerable)(session)
            .err()
            .or_else(|| claimed(h, &key))
            .unwrap_or_else(|| {
                deliver(
                    session,
                    &Steer::Message {
                        id: id.to_string(),
                        text: text.clone(),
                        origin: person,
                        at,
                    },
                )
            }),
        Act::Interrupt { session } => (h.steerable)(session)
            .err()
            .or_else(|| claimed(h, &key))
            .unwrap_or_else(|| {
                deliver(
                    session,
                    &Steer::Interrupt {
                        id: id.to_string(),
                        origin: person,
                        at,
                    },
                )
            }),
        Act::Answer { decision, choice } => {
            match decide(h, from, chat.message, decision, choice, &key) {
                Ok(d) => HostAnswer::Decided(Box::new(d)),
                Err(refused) => refused,
            }
        }
        Act::Deny { .. } | Act::Ask { .. } => {
            HostAnswer::refused("bad_command", "not an act on the chat's word")
        }
    }
}

/// `choice` given to `decision` as the person's answer via telegram, when
/// it is reversible; one that is not is rung again with its Face ID button
/// and refused `needs_face_id`.
fn decide(
    h: &Here<'_>,
    from: &DeviceId,
    message: i64,
    decision: &str,
    choice: &Choice,
    key: &str,
) -> Result<lists::Decision, HostAnswer> {
    let by = Answerer {
        user: h.user.into(),
        device: from.to_string(),
        kind: OriginKind::Person,
        session: None,
        via: Some(VIA.into()),
        role: None,
    };
    let mut face_id: Option<lists::Decision> = None;
    let mut other: Option<HostAnswer> = None;
    let done = Store::update(h.dir, h.target.now, |s| {
        let d = s
            .decision(decision)
            .ok_or_else(|| Refusal::UnknownDecision(lists::clean(decision)))?;
        // A permission prompt is the person's own: Deny from its message, Allow with Face ID (D4).
        if d.permission.is_some() {
            return Err(Refusal::PersonOnly);
        }
        // One no longer open is answered as closed, never rung again.
        if !d.reversible && d.state == lists::DecisionState::Open {
            face_id = Some(d.clone());
            return Err(Refusal::NotPermitted {
                why: ChatRefusal::NeedsFaceId.to_string(),
            });
        }
        if !d.reversible {
            return Err(match (&d.answer, d.state) {
                (Some(won), lists::DecisionState::Answered) => Refusal::AlreadyAnswered {
                    answer: won.choice.clone(),
                },
                _ => Refusal::Closed {
                    state: d.state,
                    asked_again: d.asked_again.clone(),
                },
            });
        }
        // Claimed inside the lists' lock, judged on the decision as it is now.
        if let Some(refused) = claimed(h, key) {
            other = Some(refused);
            return Err(Refusal::NotPermitted { why: String::new() });
        }
        s.answer(decision, choice, by, h.target.now).cloned()
    });
    let refusal = match done {
        Ok(Ok(d)) => {
            // A grouping proposal is the daemon's to apply (projects D17).
            super::suggestions::apply_proposal(h.dir, &d, h.target.now);
            return Ok(d);
        }
        Err(e) => {
            return Err(HostAnswer::refused(
                "host_failed",
                format!("{}'s lists could not be read or written: {e}", h.name),
            ));
        }
        Ok(Err(r)) => r,
    };
    if let Some(refused) = other {
        return Err(refused);
    }
    if let Some(d) = face_id {
        // Its ring again, a fresh one for this chat message: the decision with its Face ID button (D4).
        let open = Store::read(h.dir, h.target.now).map_or(1, |s| {
            s.decisions()
                .iter()
                .filter(|x| x.state == lists::DecisionState::Open)
                .count() as u32
        });
        let item = super::rings::Item::Decision {
            decision: d.id.clone(),
            project: d.project.clone(),
            list: d.list.clone(),
        };
        let rung = super::rings::ring(
            h.dir,
            gruntas_client::ring::Class::Decision,
            open,
            item,
            &format!("face-id:{}:{message}", d.id),
            h.target.now,
        )
        .unwrap_or(false);
        let how = if rung {
            "its message with the Approve with Face ID button is on its way to the chat"
        } else {
            "tap Approve with Face ID on its message in the chat"
        };
        return Err(HostAnswer::refused(
            NEEDS_FACE_ID,
            format!(
                "The decision {:?} on {} isn't marked reversible, so it takes Face ID: {how}.",
                lists::clean(&d.question),
                h.name
            ),
        ));
    }
    Err(match refusal {
        Refusal::PersonOnly => HostAnswer::refused(
            Refusal::PersonOnly.code(),
            format!(
                "That decision on {} is a permission prompt: Deny it from its message, or Allow it with Face ID there.",
                h.name
            ),
        ),
        r => HostAnswer::refused(r.code(), format!("{}: {r}", h.name)),
    })
}

/// A chat act from the device `from` on this daemon, `host` by name: the
/// assistant record re-read from the registry before judging, as every
/// act of the assistant's is (`super::assistant::followed`).
pub(crate) fn answer(
    c: &super::auto::Config,
    host: &str,
    id: &str,
    from: &DeviceId,
    command: HostCommand,
) -> HostAnswer {
    let Some(dir) = c.socket.parent() else {
        return HostAnswer::refused(
            "host_failed",
            "this machine's daemon has no directory to keep its lists in",
        );
    };
    let (record, me, user) = match super::assistant::followed(c) {
        Ok(f) => f,
        Err(refused) => return refused,
    };
    let t = super::assistant::target(
        Some(&record),
        me,
        super::assistant::setting(&c.sessions),
        jiff::Timestamp::now(),
    );
    let name = gruntas_client::ring::machine_name(host);
    let used = super::plans::dir(&c.sessions);
    let steerable = |session: &str| super::god::run::target(c, session).map(|_| ());
    let h = Here {
        target: &t,
        remote: super::remote::level(&c.sessions),
        name: &name,
        dir,
        user: &user,
        used: &used,
        steerable: &steerable,
    };
    act(&h, from, id, command, &|session, s| {
        super::god::deliver(c, session, s)
    })
}
