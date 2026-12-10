//! An answer intent and its retraction (central state D11, D12, D15;
//! R-CST-11, R-CST-14, R-CST-15).
//!
//! An **answer intent** is a write-once answer record, signed by the
//! answering device like every record, binding every field D11 names
//! (`AnswerIntent`). A person's answer from a remote surface (the browser,
//! Telegram, the iPhone) is also signed by that surface's **approval
//! key** (the Telegram train's, which only a person unlocks with the
//! passkey or Face ID) over `LABEL_ANSWER_APPROVAL_V1 ‖ SHA-256 of the
//! intent's JSON as signed`; the intent's `verified` says the person
//! passed the passkey or Face ID for this very answer, which a free-text
//! answer or one to a decision not marked reversible needs (D15). Which
//! approval keys count is the reader's: the Telegram train's verified,
//! pinned keys, handed to the fold as `PersonKey`s.
//!
//! A **retraction** names an answer id and is honoured when the holder's
//! daemon sees it before ruling (`fold`). Only the device that sent the
//! intent retracts it. It is a record of its own kind, `Kind::Retraction`
//! (the registry's `retraction`), write-once like the intent, so neither
//! can be served as the other.

use super::{
    FIRST_VERSION, IdKey, Kind, Opened, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer,
};
use crate::assistant::basis::Basis;
use crate::e2e::{self, DeviceId, SigningKey, SigningPublic, StoreSignature};
use crate::lists::{Choice, Decision};
use crate::protocol::{OriginKind, OriginRole};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The format of an intent's body (`AnswerIntent::format`).
pub const INTENT_V1: u32 = 1;
/// How long an intent is good for (D11): its `notAfter` is at most this
/// after its creation.
pub const INTENT_SECONDS: i64 = 7 * 24 * 60 * 60;
/// The most parents of the answering session an intent names (D11).
pub const MAX_ANCESTRY: usize = 8;

/// Where an answer came from (D11): who, which session and whether it is
/// attended, the channel, the role, and the session's ancestry. All of it
/// is the answering device's word (the spec's accepted risk).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IntentOrigin {
    pub kind: OriginKind,
    /// The answering session, for an agent's answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub attended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<OriginRole>,
    /// The answering session's parents, nearest first, at most
    /// `MAX_ANCESTRY`: what "the asker or a session it started" is judged
    /// by (D13).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestry: Vec<String>,
}

/// An answer intent (D11): every field it binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnswerIntent {
    /// `INTENT_V1`.
    pub format: u32,
    /// The person's user id.
    pub user: String,
    /// The list's record id, hex.
    pub list: String,
    pub decision: String,
    /// `question_hash` of the decision as the answerer read it, hex.
    pub question: String,
    pub choice: Choice,
    /// The answering device, hex: the record's signer.
    pub device: String,
    pub origin: IntentOrigin,
    /// The assistant's basis, for a rule answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<Basis>,
    /// The user key generation it is sealed under.
    pub generation: u32,
    /// The random answer id (16 bytes), hex: what names its record.
    pub answer: String,
    /// RFC 3339, the answering device's clock: its signed time.
    pub created_at: String,
    /// RFC 3339; at most `INTENT_SECONDS` after `created_at`.
    pub not_after: String,
    /// That the person passed the passkey or Face ID for this answer
    /// (D15): only an approval key's signature makes it count.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
}

/// An approval key's signature over an intent (D12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    /// The approval key's Ed25519 public key, hex.
    pub key: String,
    /// Over `approval_message`, hex.
    pub signature: String,
}

/// An answer record's body: an intent (its JSON as signed, and the
/// approval key's signature over it when it is a remote surface's
/// person's answer), or a retraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AnswerBody {
    Intent {
        intent: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval: Option<Approval>,
    },
    Retraction {
        /// The retracted intent's answer id, hex.
        answer: String,
        decision: String,
        /// RFC 3339, the retracting device's clock.
        at: String,
    },
}

/// A random answer id.
pub fn answer_id() -> [u8; 16] {
    e2e::random()
}

/// The hash an intent binds of the decision as its answerer read it (D11):
/// SHA-256 over `LABEL_QUESTION_V1`, the decision's id, its question and
/// each option's id and label, each u32-length-prefixed. A decision asked
/// again differently does not take an answer to the old question.
pub fn question_hash(d: &Decision) -> [u8; 32] {
    let mut m = Vec::new();
    for part in [d.id.as_bytes(), d.question.as_bytes()].into_iter().chain(
        d.options
            .iter()
            .flat_map(|o| [o.id.as_bytes(), o.label.as_bytes()]),
    ) {
        m.extend_from_slice(&(part.len() as u32).to_be_bytes());
        m.extend_from_slice(part);
    }
    e2e::labelled_hash(e2e::LABEL_QUESTION_V1, &m)
}

/// What an approval key signs over an intent: `LABEL_ANSWER_APPROVAL_V1 ‖
/// SHA-256 of the intent's JSON`.
pub fn approval_message(intent_json: &[u8]) -> Vec<u8> {
    [
        e2e::LABEL_ANSWER_APPROVAL_V1,
        &super::sealed_hash(intent_json),
    ]
    .concat()
}

/// `intent` signed by the approval key `approver` (an Ed25519 key, as the
/// Telegram train's approval key is): a remote surface's person's answer.
pub fn approve(intent_json: &[u8], approver: &SigningKey) -> Approval {
    let signature = approver
        .sign_labelled(
            StoreSignature::AnswerApproval,
            &approval_message(intent_json),
        )
        .expect("the message carries its label");
    Approval {
        key: e2e::hex(&approver.public().0),
        signature: e2e::hex(&signature),
    }
}

/// `intent` as its answer record, sealed and signed by the writer, and
/// approved by `approver` when it is a remote surface's person's answer.
/// Its id is the id key's for its answer id.
pub fn seal_intent(
    intent: &AnswerIntent,
    approver: Option<&SigningKey>,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    let answer = answer_bytes(&intent.answer)
        .ok_or_else(|| Refusal::Unreadable("the answer id is not 16 bytes of hex".into()))?;
    let json = serde_json::to_string(intent).expect("an intent encodes");
    let approval = approver.map(|a| approve(json.as_bytes(), a));
    let body = serde_json::to_vec(&AnswerBody::Intent {
        intent: json,
        approval,
    })
    .expect("an answer encodes");
    let id = ids.answer(&answer);
    super::seal(
        &Write {
            kind: Kind::Answer,
            id,
            version: FIRST_VERSION,
            previous: None,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

/// The retraction of the intent `answer` on `decision`, as its record.
pub fn seal_retraction(
    answer: &str,
    decision: &str,
    at: &str,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    let bytes = answer_bytes(answer)
        .ok_or_else(|| Refusal::Unreadable("the answer id is not 16 bytes of hex".into()))?;
    let body = serde_json::to_vec(&AnswerBody::Retraction {
        answer: answer.into(),
        decision: decision.into(),
        at: at.into(),
    })
    .expect("a retraction encodes");
    let id = ids.retraction(&bytes, &by.device);
    super::seal(
        &Write {
            kind: Kind::Retraction,
            id,
            version: FIRST_VERSION,
            previous: None,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

fn answer_bytes(hex: &str) -> Option<[u8; 16]> {
    (hex.len() == 32 && !hex.bytes().any(|b| b.is_ascii_uppercase()))
        .then(|| e2e::unhex(hex))
        .flatten()
        .and_then(|b| b.try_into().ok())
}

/// An answer record opened (`open_answer`): who signed it, and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answered {
    pub signer: DeviceId,
    pub id: RecordId,
    pub what: Answer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Intent {
        intent: Box<AnswerIntent>,
        /// The intent's JSON as signed, which an approval signs.
        json: String,
        approval: Option<Approval>,
    },
    Retraction {
        answer: String,
        decision: String,
        at: String,
    },
}

/// The answer record `stored`, opened (`store::open`) and held to its own
/// fields: of the person `user`; named by the id key's id for its answer
/// id (an intent copied to another id does not count); the intent's device
/// its signer and its generation the one it is sealed under; its ancestry
/// within `MAX_ANCESTRY`. Whether it may answer the decision is the
/// fold's (`fold::fold`).
pub fn open_answer(
    stored: &Stored,
    user: &str,
    ids: &IdKey,
    r: &Reader<'_>,
) -> Result<Answered, Refusal> {
    let opened: Opened = super::open(stored, None, r)?;
    let bad = |why: &str| Refusal::Unreadable(why.into());
    let what = match (opened.kind, opened.body::<AnswerBody>()?) {
        (
            Kind::Answer,
            AnswerBody::Intent {
                intent: json,
                approval,
            },
        ) => {
            let intent: AnswerIntent = serde_json::from_str(&json).map_err(|e| {
                Refusal::Unreadable(format!(
                    "the intent does not decode: {}",
                    e.to_string().escape_debug()
                ))
            })?;
            let answer = answer_bytes(&intent.answer)
                .ok_or_else(|| bad("the answer id is not 16 bytes of hex"))?;
            if intent.format != INTENT_V1 {
                return Err(Refusal::Unreadable(format!(
                    "the intent is format {}, not one this gruntas reads — upgrade gruntas",
                    intent.format
                )));
            }
            if ids.answer(&answer) != opened.id {
                return Err(bad("the intent is stored under another answer's id"));
            }
            if intent.user != user
                || intent.device != opened.signer.to_string()
                || intent.generation != opened.generation
            {
                return Err(bad(
                    "the intent names another person, device or key generation than its record's",
                ));
            }
            if intent.origin.ancestry.len() > MAX_ANCESTRY {
                return Err(Refusal::Unreadable(format!(
                    "the intent names {} ancestors, more than {MAX_ANCESTRY}",
                    intent.origin.ancestry.len()
                )));
            }
            Answer::Intent {
                intent: Box::new(intent),
                json,
                approval,
            }
        }
        (
            Kind::Retraction,
            AnswerBody::Retraction {
                answer,
                decision,
                at,
            },
        ) => {
            let bytes = answer_bytes(&answer)
                .ok_or_else(|| bad("the retracted answer id is not 16 bytes of hex"))?;
            if ids.retraction(&bytes, &opened.signer) != opened.id {
                return Err(bad("the retraction is stored under another answer's id"));
            }
            Answer::Retraction {
                answer,
                decision,
                at,
            }
        }
        (Kind::Answer | Kind::Retraction, _) => {
            return Err(bad("its body is not of its record's kind"));
        }
        _ => return Err(bad("it is not an answer or retraction record")),
    };
    Ok(Answered {
        signer: opened.signer,
        id: opened.id,
        what,
    })
}

/// An approval key a reader takes (the Telegram train's `ApprovalKeys::
/// listed`, pinned): the browser device it belongs to, and its public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonKey {
    pub device: DeviceId,
    pub key: SigningPublic,
}

/// Whether `approval` is a good signature over `json` by one of `keys`
/// belonging to `signer`, the device that sent the intent.
pub fn approved(approval: &Approval, json: &str, signer: &DeviceId, keys: &[PersonKey]) -> bool {
    let (Some(key), Some(signature)) = (e2e::unhex(&approval.key), e2e::unhex(&approval.signature))
    else {
        return false;
    };
    keys.iter()
        .filter(|k| k.device == *signer && k.key.0[..] == key[..])
        .any(|k| {
            k.key
                .verify_labelled(
                    StoreSignature::AnswerApproval,
                    &signature,
                    &approval_message(json.as_bytes()),
                )
                .is_ok()
        })
}
