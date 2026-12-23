//! The inbox's central store (central state D18–D20, R-CST-14, R-CST-17;
//! CS09): what the browser device reads of the store, and the one record
//! it writes there, a person's answer intent. Plain Rust, as `device` is:
//! `lib.rs` is only the bridge, and `cargo test` runs it natively.
//!
//! - **The cache** (`Cache`) is the reader's (D20): the cursor it read the
//!   feed to, the records it accepted with their sealed bytes, the pin of
//!   every id it ever accepted, and the id key's record, sealed. Nothing in
//!   it opens without the user keys, so the key origin keeps it as it is
//!   and the inbox draws from it before the network answers.
//! - **A feed page** (`apply`) is the registry's answer, untrusted: every
//!   record is opened against the verified device list and its pin before
//!   it replaces the one kept, so a rollback or a fork keeps the last good
//!   version and says so.
//! - **The view** (`view`) is every session by machine (as a board, which
//!   the inbox already draws), every list with its decisions folded
//!   (`fold::fold`) and the progress of each answer this browser gave, and
//!   each machine's head: fresh while the registry wrote it within the
//!   presence lapse, by the reader's clock (D8).
//! - **An answer** (`answer`) is an intent sealed and signed by this
//!   browser, and signed by its approval key from a seed only a passkey or
//!   Face ID ceremony derives (D12, D15): with no seed nothing is sealed,
//!   so free text, or anything, cannot be sent without the ceremony.

use gruntas_core::device_chain::{Chain, Kind as DeviceKind};
use gruntas_core::e2e::{self, DeviceId, SigningKey, SigningPublic};
use gruntas_core::lists::{Choice, Decision, DecisionState, List};
use gruntas_core::protocol::OriginKind;
use gruntas_core::status::{Board, Task};
use gruntas_core::store::fold::{self, By, ListRecord};
use gruntas_core::store::intent::{self, Answer, AnswerIntent, Answered, IntentOrigin, PersonKey};
use gruntas_core::store::{
    self as core, IdKey, Kind, Pin, Reader, RecordId, Refusal, Stored, Writer, head, session,
};
use gruntas_core::user_key::UserKeys;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How long a machine's head counts as fresh after the registry took it:
/// the presence lapse (the harness's `announce::TTL`, 30 s), as boards are
/// read (D8).
pub const LAPSE_MS: i64 = 30_000;

/// How long a holder's machine is offline before the inbox offers to
/// continue its session on another machine (D18).
pub const CONTINUE_AFTER_MS: i64 = 10 * 60 * 1000;

/// The most a cache may be, as the key origin hands it back.
const MAX_CACHE: usize = 32 << 20;

/// What the browser keeps of one record: the registry's envelope, its
/// sealed bytes, and when the registry wrote that version (its own clock,
/// never later than the reader's).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cached {
    kind: Kind,
    version: u64,
    /// Hex.
    sealed: String,
    received_ms: i64,
}

/// An answer this browser sent: shown `Sent` until the feed carries it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    list: String,
    decision: String,
    at_ms: i64,
}

/// The reader's cache (D20).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cache {
    /// The person it was read for: a cache of another is not used.
    person: String,
    cursor: u64,
    records: BTreeMap<String, Cached>,
    /// Every id ever accepted, a removed one's included: (version, hash hex).
    pins: BTreeMap<String, (u64, String)>,
    /// The id key's record as the registry held it: revision, sealed hex.
    #[serde(default)]
    id_key: Option<(u64, String)>,
    /// The approval keys' record as the registry held it: revision, sealed
    /// hex. Kept so a person's own answer verifies on the first, cached
    /// draw (D12).
    #[serde(default)]
    approval: Option<(u64, String)>,
    #[serde(default)]
    sent: BTreeMap<String, Sent>,
    /// The ids a snapshot (`since=0`) carried so far: those it did not are
    /// dropped once its last page is in.
    #[serde(default)]
    snapshot: Option<BTreeSet<String>>,
}

/// One record of a feed page, as the registry sends it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FeedRecord {
    id: String,
    kind: String,
    version: u64,
    updated_at: String,
    sealed: String,
}

/// A feed page (`gruntas_api::state`'s wire contract), untrusted.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FeedPage {
    records: Vec<FeedRecord>,
    removed: Vec<FeedRecord>,
    next: u64,
    more: bool,
}

/// The store as the browser holds it: the cache, the id key opened from
/// it, and the approval keys it takes.
#[derive(Default)]
pub struct State {
    cache: Cache,
    ids: Option<IdKey>,
    approval: Vec<PersonKey>,
    /// Said of the last page applied: records refused, a fork kept out.
    problems: Vec<String>,
    /// Each list's holder session and project, as the last view opened
    /// them.
    held: Vec<(String, String)>,
}

/// A machine as the store shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreMachine {
    pub device: String,
    pub name: String,
    /// It has a head in the store: it announces the store (D22).
    pub capable: bool,
    /// Its head was written within the presence lapse (D8).
    pub fresh: bool,
    /// When the registry last took its head, Unix ms; none: never.
    pub head_ms: Option<i64>,
    /// Its sessions as one board, from their records.
    pub board: Board,
}

/// An answer's progress (D19): `sent`, `queued` for the holder's machine,
/// `accepted` or `refused` by it with the reason; or, said by this reader
/// and never by the holder, `replaced` by a later answer or `set_aside`
/// (expired, retracted, not verifying) with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub answer: String,
    pub state: &'static str,
    /// The person's own answer, or an agent's.
    pub by: Option<By>,
    pub choice: Option<Choice>,
    /// This browser gave it.
    pub mine: bool,
    pub reason: Option<String>,
}

/// One decision of a list, folded.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreDecision {
    pub decision: Decision,
    /// The answer that stands, if one does.
    pub effective: Option<Progress>,
    /// Every answer read for it, and each this browser sent not yet read.
    pub answers: Vec<Progress>,
}

/// A list as the store shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreList {
    /// The record's id, hex.
    pub id: String,
    pub list: List,
    pub decisions: Vec<StoreDecision>,
    /// The machine hosting the holder session, from its session record.
    pub holder_device: Option<String>,
    pub holder_name: Option<String>,
    /// That machine's head is fresh.
    pub holder_online: bool,
    /// How long that machine has been offline, ms: since the registry
    /// last took its head.
    pub holder_offline_ms: Option<i64>,
    /// Offline for `CONTINUE_AFTER_MS`: the inbox offers to continue the
    /// holder session elsewhere (D18).
    pub continue_offered: bool,
}

/// What the inbox draws from the store.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreView {
    /// The cursor to ask the feed with next.
    pub cursor: u64,
    /// A page was cut at its size: ask again at once.
    pub more: bool,
    /// The id key is held: lists and sessions read.
    pub keyed: bool,
    pub machines: Vec<StoreMachine>,
    pub lists: Vec<StoreList>,
    pub problems: Vec<String>,
}

/// An answer intent, sealed and signed as the PUT that writes it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerPut {
    pub answer: String,
    pub request: crate::device::SignedRequest,
}

fn wire_kind(s: &str) -> Option<Kind> {
    Some(match s {
        "session" => Kind::Session,
        "list" => Kind::List,
        "answer" => Kind::Answer,
        // Its own kind, sealed as such (`intent::seal_retraction`).
        "retraction" => Kind::Retraction,
        "head" => Kind::Head,
        // The change log is the god agent's and the CLI's, not the inbox's.
        _ => return None,
    })
}

fn ms_of(rfc3339: &str) -> Option<i64> {
    rfc3339
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

impl State {
    /// The store as the cache `bytes` keeps it, for `person`; a cache of
    /// another person, or one that does not read, is started afresh.
    pub fn load(person: &str, bytes: Option<&[u8]>) -> State {
        let cache = bytes
            .filter(|b| b.len() <= MAX_CACHE)
            .and_then(|b| serde_json::from_slice::<Cache>(b).ok())
            .filter(|c| c.person == person);
        State {
            cache: cache.unwrap_or_else(|| Cache {
                person: person.to_string(),
                ..Cache::default()
            }),
            ..State::default()
        }
    }

    pub fn person(&self) -> &str {
        &self.cache.person
    }

    /// The cache, to keep as it is.
    pub fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.cache).expect("the cache encodes")
    }

    /// The id key from its record, sealed, at `revision`, and kept in the
    /// cache; with none given, the one the cache keeps.
    pub fn keys(
        &mut self,
        id_key: Option<(&[u8], u64)>,
        approval: Option<(&[u8], u64)>,
        keys: &UserKeys,
        chain: &Chain,
    ) -> Result<(), String> {
        let r = Reader { keys, chain };
        let person = self.cache.person.clone();
        // The approval keys are taken even when the id key does not open:
        // its error is answered after.
        let mut ids = Ok(());
        if let Some((sealed, revision)) = id_key {
            ids = core::id_key::open(sealed, revision, &person, &r)
                .map_err(|e| e.to_string())
                .map(|key| {
                    self.cache.id_key = Some((revision, e2e::hex(sealed)));
                    self.ids = Some(key);
                });
        } else if self.ids.is_none()
            && let Some((revision, sealed)) = &self.cache.id_key
        {
            ids = e2e::unhex(sealed)
                .ok_or_else(|| "the cached id key is not hex".to_string())
                .and_then(|sealed| {
                    core::id_key::open(&sealed, *revision, &person, &r).map_err(|e| e.to_string())
                })
                .map(|key| self.ids = Some(key));
        }
        // An approval keys record older than the one kept is not taken: a
        // registry cannot bring back a key the person removed.
        let approval = approval.filter(|(_, revision)| {
            self.cache
                .approval
                .as_ref()
                .is_none_or(|(kept, _)| revision >= kept)
        });
        let cached;
        let approval = match approval {
            Some(a) => Some(a),
            None if self.approval.is_empty() => {
                cached = self
                    .cache
                    .approval
                    .as_ref()
                    .and_then(|(revision, sealed)| Some((e2e::unhex(sealed)?, *revision)));
                cached.as_ref().map(|(s, r)| (s.as_slice(), *r))
            }
            None => None,
        };
        if let Some((sealed, revision)) = approval {
            use gruntas_core::assistant::{OpenRecord, open_record};
            let at = OpenRecord {
                person: &person,
                keys,
                chain,
                seen: None,
                pins: &[],
                epoch: 0,
                attributed: false,
                floors: gruntas_core::assistant::attributed::Floors::NONE,
            };
            let opened = open_record::<gruntas_core::approval::ApprovalKeys>(sealed, &at)
                .map_err(|e| format!("the published approval keys do not open: {e}"))?;
            if opened.revision != revision {
                return Err(format!(
                    "the registry holds the approval keys at revision {revision}, and they carry {}",
                    opened.revision
                ));
            }
            let listed: Vec<DeviceId> = opened
                .record
                .listed(&person, chain)
                .into_iter()
                .map(|l| l.device)
                .collect();
            self.approval = opened
                .record
                .keys
                .iter()
                .filter_map(|k| {
                    let device = DeviceId::parse(&k.device).filter(|d| listed.contains(d))?;
                    let key: [u8; 32] = e2e::unhex(&k.key)?.try_into().ok()?;
                    Some(PersonKey {
                        device,
                        key: SigningPublic(key),
                    })
                })
                .collect();
            self.cache.approval = Some((revision, e2e::hex(sealed)));
        }
        ids
    }

    /// Whether a list this browser opened from the store, of `project`, is
    /// held by `session`: what a continue may name.
    pub fn holds(&self, session: &str, project: &str) -> bool {
        self.held
            .iter()
            .any(|(s, p)| s.eq_ignore_ascii_case(session) && p == project)
    }

    /// The cursor the feed is asked from next.
    pub fn cursor(&self) -> u64 {
        self.cache.cursor
    }

    /// A feed page asked `since`, applied: each record opened against its
    /// pin before it replaces the one kept; removed ones dropped, their
    /// pins kept. A `since=0` page starts a snapshot, whose last page drops
    /// what it did not carry. Answers whether more is there at once.
    pub fn apply(
        &mut self,
        since: u64,
        body: &[u8],
        now_ms: i64,
        keys: &UserKeys,
        chain: &Chain,
    ) -> Result<bool, String> {
        let page: FeedPage = serde_json::from_slice(body)
            .map_err(|e| format!("the registry's feed does not read: {e}"))?;
        if page.next == 0 || (since != 0 && page.next < since) {
            return Err("the registry's feed gave no cursor after this one".into());
        }
        if since != self.cache.cursor {
            return Err("that page is not the one after this browser's cursor".into());
        }
        self.problems.clear();
        let r = Reader { keys, chain };
        if since == 0 && self.cache.snapshot.is_none() {
            self.cache.snapshot = Some(BTreeSet::new());
        }
        for rec in &page.records {
            let (Some(kind), Some(id)) = (wire_kind(&rec.kind), RecordId::parse(&rec.id)) else {
                continue;
            };
            let Some(sealed) = e2e::unhex(&rec.sealed) else {
                self.problems.push(format!(
                    "the registry served record {} with bytes that are not hex",
                    rec.id
                ));
                continue;
            };
            if let Some(s) = self.cache.snapshot.as_mut() {
                s.insert(rec.id.clone());
            }
            let pin = self.pin(&rec.id);
            match core::open(
                &Stored {
                    id,
                    kind,
                    version: rec.version,
                    sealed: sealed.clone(),
                },
                pin.as_ref(),
                &r,
            ) {
                Ok(opened) => {
                    self.cache.pins.insert(
                        rec.id.clone(),
                        (opened.pin.version, e2e::hex(&opened.pin.hash)),
                    );
                    // The same version served again keeps when it was first
                    // taken: a registry re-serving a stale head with a new
                    // time does not make its machine look up (D8).
                    let received_ms = match self.cache.records.get(&rec.id) {
                        Some(c) if c.version == rec.version => c.received_ms,
                        _ => ms_of(&rec.updated_at).map_or(now_ms, |t| t.min(now_ms)),
                    };
                    self.cache.records.insert(
                        rec.id.clone(),
                        Cached {
                            kind,
                            version: rec.version,
                            sealed: rec.sealed.clone(),
                            received_ms,
                        },
                    );
                }
                // The last good version stays: the registry served a
                // conflicting one (D23).
                Err(
                    e @ (Refusal::Fork { .. }
                    | Refusal::Rollback { .. }
                    | Refusal::BrokenChain { .. }),
                ) => {
                    let what = if kind == Kind::List {
                        "list"
                    } else {
                        kind.wire()
                    };
                    self.problems.push(format!("The registry served a conflicting version of this {what}; showing the last good one. ({e})"));
                }
                Err(e) => {
                    self.cache.records.remove(&rec.id);
                    self.problems
                        .push(format!("A {} record was refused: {e}", kind.wire()));
                }
            }
        }
        for rec in &page.removed {
            if self.cache.snapshot.is_none() {
                self.cache.records.remove(&rec.id);
            }
        }
        if !page.more
            && let Some(seen) = self.cache.snapshot.take()
        {
            self.cache.records.retain(|id, _| seen.contains(id));
        }
        self.cache.cursor = page.next;
        Ok(page.more)
    }

    /// The feed answered that the cursor is past its end (422): the next
    /// read is a snapshot.
    pub fn restart(&mut self) {
        self.cache.cursor = 0;
        self.cache.snapshot = None;
    }

    fn pin(&self, id: &str) -> Option<Pin> {
        let (version, hash) = self.cache.pins.get(id)?;
        Some(Pin {
            version: *version,
            hash: e2e::unhex(hash)?.try_into().ok()?,
        })
    }

    fn stored(id: &str, c: &Cached) -> Option<Stored> {
        Some(Stored {
            id: RecordId::parse(id)?,
            kind: c.kind,
            version: c.version,
            sealed: e2e::unhex(&c.sealed)?,
        })
    }

    /// Every record of `kind` kept, opened.
    fn opened<T>(
        &self,
        kind: Kind,
        mut open: impl FnMut(&Stored) -> Result<T, Refusal>,
    ) -> Vec<(String, &Cached, T)> {
        self.cache
            .records
            .iter()
            .filter(|(_, c)| c.kind == kind)
            .filter_map(|(id, c)| Some((id.clone(), c, open(&State::stored(id, c)?).ok()?)))
            .collect()
    }

    /// What the inbox draws, at `now_ms`, for the browser `me`.
    pub fn view(
        &mut self,
        me: &DeviceId,
        now_ms: i64,
        keys: &UserKeys,
        chain: &Chain,
        more: bool,
    ) -> StoreView {
        let r = Reader { keys, chain };
        let mut problems = self.problems.clone();
        let Some(ids) = &self.ids else {
            return StoreView {
                cursor: self.cache.cursor,
                more,
                keyed: false,
                machines: Vec::new(),
                lists: Vec::new(),
                problems,
            };
        };
        let name = |d: &str| {
            chain
                .devices()
                .iter()
                .find(|x| x.id().to_string() == d)
                .map(|x| x.name.clone())
        };
        // Heads: when the registry last took each machine's.
        let heads: BTreeMap<String, i64> = self
            .opened(Kind::Head, |s| head::open_head(s, None, ids, &r))
            .into_iter()
            .map(|(_, c, (h, _))| (h.device, c.received_ms))
            .collect();
        let fresh = |d: &str| heads.get(d).is_some_and(|at| now_ms - at <= LAPSE_MS);
        let sessions: Vec<(session::SessionRecord, i64)> = self
            .opened(Kind::Session, |s| session::open_session(s, None, ids, &r))
            .into_iter()
            .map(|(_, c, (s, _))| (s, c.received_ms))
            .collect();
        let mut machines: Vec<StoreMachine> = chain
            .devices()
            .iter()
            .filter(|d| d.kind == DeviceKind::Device)
            .map(|d| {
                let device = d.id().to_string();
                let tasks: Vec<Task> = sessions
                    .iter()
                    .filter(|(s, _)| s.device == device)
                    .map(|(s, _)| s.task.clone())
                    .collect();
                let published_at = sessions
                    .iter()
                    .filter(|(s, _)| s.device == device)
                    .map(|(s, _)| s.published_at.clone())
                    .max()
                    .unwrap_or_default();
                let board = Board {
                    device: device.clone(),
                    published_at,
                    sessions: tasks.iter().map(|t| t.id.clone()).collect(),
                    tasks,
                    load_history: Vec::new(),
                };
                StoreMachine {
                    capable: heads.contains_key(&device),
                    fresh: fresh(&device),
                    head_ms: heads.get(&device).copied(),
                    name: d.name.clone(),
                    device,
                    board,
                }
            })
            .collect();
        machines.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.device.cmp(&b.device)));
        // Answers, by list.
        let mut answers: Vec<Answered> = self
            .opened(Kind::Answer, |s| {
                intent::open_answer(s, &self.cache.person, ids, &r)
            })
            .into_iter()
            .map(|(_, _, a)| a)
            .collect();
        answers.extend(
            self.opened(Kind::Retraction, |s| {
                intent::open_answer(s, &self.cache.person, ids, &r)
            })
            .into_iter()
            .map(|(_, _, a)| a),
        );
        let now = jiff::Timestamp::from_millisecond(now_ms).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
        let mut lists = Vec::new();
        for (id, c, record) in self.opened(Kind::List, |s| open_list(s, ids, &r)) {
            let holder_session = &record.list.holder.session;
            let holder = sessions
                .iter()
                .filter(|(s, _)| s.task.id.eq_ignore_ascii_case(holder_session))
                .map(|(s, _)| s.device.clone())
                .next();
            let rid = RecordId::parse(&id).expect("a kept id parses");
            let cx = fold::Context {
                list: &rid,
                holder_device: holder.as_deref().and_then(DeviceId::parse),
                approval_keys: &self.approval,
                now,
            };
            let folded = fold::fold(&record, &answers, &cx);
            let online = holder.as_deref().is_some_and(fresh);
            let offline_ms = holder.as_deref().filter(|_| !online).map(|d| {
                heads
                    .get(d)
                    .map_or(now_ms - c.received_ms, |at| now_ms - at)
                    .max(0)
            });
            let decisions = record
                .decisions
                .iter()
                .zip(folded)
                .map(|(d, f)| self.decision(d, f, &id, &answers, me))
                .collect();
            lists.push(StoreList {
                id,
                continue_offered: offline_ms.is_some_and(|ms| ms >= CONTINUE_AFTER_MS),
                holder_name: holder.as_deref().and_then(name),
                holder_device: holder,
                holder_online: online,
                holder_offline_ms: offline_ms,
                decisions,
                list: record.list,
            });
        }
        self.held = lists
            .iter()
            .map(|l| (l.list.holder.session.clone(), l.list.project.clone()))
            .collect();
        let refused = self
            .cache
            .records
            .iter()
            .filter(|(_, c)| matches!(c.kind, Kind::List | Kind::Session))
            .count()
            .saturating_sub(lists.len() + sessions.len());
        if refused > 0 {
            problems.push(format!(
                "{refused} of your store's records did not open on this browser"
            ));
        }
        StoreView {
            cursor: self.cache.cursor,
            more,
            keyed: true,
            machines,
            lists,
            problems,
        }
    }

    fn decision(
        &self,
        d: &Decision,
        f: fold::Folded,
        list: &str,
        answers: &[Answered],
        me: &DeviceId,
    ) -> StoreDecision {
        let of = |answer: &str| {
            answers.iter().find_map(|a| match &a.what {
                Answer::Intent { intent, .. } if intent.answer == answer => {
                    Some((a.signer, intent.as_ref()))
                }
                _ => None,
            })
        };
        let progress =
            |answer: &str, state: &'static str, by: Option<By>, reason: Option<String>| {
                let (signer, choice) =
                    of(answer).map_or((None, None), |(s, i)| (Some(s), Some(i.choice.clone())));
                Progress {
                    answer: answer.to_string(),
                    state,
                    by,
                    choice,
                    mine: signer == Some(*me),
                    reason,
                }
            };
        let mut out = Vec::new();
        let effective = f.effective.as_ref().map(|e| {
            let p = Progress {
                answer: e.answer.clone().unwrap_or_default(),
                state: if e.applied { "accepted" } else { "queued" },
                by: Some(e.by),
                choice: Some(e.choice.clone()),
                mine: e
                    .answer
                    .as_deref()
                    .and_then(of)
                    .is_some_and(|(s, _)| s == *me),
                reason: None,
            };
            if e.answer.is_some() {
                out.push(p.clone());
            }
            p
        });
        out.extend(
            f.queued
                .iter()
                .map(|a| progress(a, "queued", Some(By::Agent), None)),
        );
        // Only the holder's machine refuses (D19): its ruling, or the
        // decision it applied. Anything else this reader set aside itself.
        out.extend(f.replaced.iter().map(|a| {
            progress(
                a,
                "replaced",
                None,
                Some("a later answer replaced it".into()),
            )
        }));
        out.extend(f.ignored.iter().map(|(a, why)| match why {
            fold::Reason::Refused(r) => progress(a, "refused", None, Some(r.clone())),
            fold::Reason::AlreadyApplied => progress(a, "refused", None, Some(why.to_string())),
            _ => progress(a, "set_aside", None, Some(why.to_string())),
        }));
        for (answer, s) in &self.cache.sent {
            if s.list == list && s.decision == d.id && !out.iter().any(|p| &p.answer == answer) {
                out.push(Progress {
                    answer: answer.clone(),
                    state: "sent",
                    by: Some(By::Person),
                    choice: None,
                    mine: true,
                    reason: None,
                });
            }
        }
        StoreDecision {
            decision: d.clone(),
            effective,
            answers: out,
        }
    }

    /// The person's answer to `decision` of the list `list`, sealed as an
    /// intent by this browser (`by`) and approved by the key from `seed`,
    /// which a passkey or Face ID ceremony derived for this answer (D12,
    /// D15): `verified`. Refused for a list or decision this browser did
    /// not open, one already applied or withdrawn, a permission prompt
    /// (approvals stay live, D2), and a choice the decision does not take.
    #[allow(clippy::too_many_arguments)]
    pub fn answer(
        &mut self,
        list: &str,
        decision: &str,
        choice: &Choice,
        seed: Option<&[u8]>,
        via: Option<String>,
        by: &Writer<'_>,
        chain: &Chain,
        now_ms: i64,
    ) -> Result<(RecordId, Vec<u8>, String), String> {
        let Some(seed) = seed.filter(|s| s.len() == 32) else {
            return Err("an answer from this browser is signed by its approval key, which only your passkey or Face ID unlocks: confirm it first".into());
        };
        let ids = self
            .ids
            .as_ref()
            .ok_or("the store's id key is not read yet")?;
        let r = Reader {
            keys: by.keys,
            chain,
        };
        let c = self
            .cache
            .records
            .get(list)
            .filter(|c| c.kind == Kind::List)
            .ok_or("that list is not one this browser opened from the store")?;
        let record = open_list(
            &State::stored(list, c).ok_or("that list is not one this browser opened")?,
            ids,
            &r,
        )
        .map_err(|e| e.to_string())?;
        let d = record
            .decisions
            .iter()
            .find(|d| d.id == decision)
            .ok_or("that decision is not in the list this browser opened")?;
        if matches!(d.state, DecisionState::Applied | DecisionState::Withdrawn)
            || record
                .rulings
                .iter()
                .any(|x| x.decision == d.id && x.verdict == fold::Verdict::Applied)
        {
            return Err("that decision was already settled".into());
        }
        if d.permission.is_some() {
            return Err("a permission prompt is answered live, on its machine".into());
        }
        let choice = choice.cleaned(&d.options).map_err(|e| e.to_string())?;
        if let Some(v) = &via
            && (v.is_empty()
                || v.chars().count() > gruntas_core::lists::MAX_VIA
                || gruntas_core::lists::clean(v) != *v)
        {
            return Err("a channel is empty, too long or not printable as given".into());
        }
        let created = jiff::Timestamp::from_millisecond(now_ms)
            .map_err(|_| "the time is not a Unix time in milliseconds")?;
        let not_after = created
            .checked_add(jiff::SignedDuration::from_secs(intent::INTENT_SECONDS))
            .map_err(|e| e.to_string())?;
        let answer = e2e::hex(&intent::answer_id());
        let it = AnswerIntent {
            format: intent::INTENT_V1,
            user: self.cache.person.clone(),
            list: list.to_string(),
            decision: d.id.clone(),
            question: e2e::hex(&intent::question_hash(d)),
            choice,
            device: by.device.to_string(),
            origin: IntentOrigin {
                kind: OriginKind::Person,
                session: None,
                attended: true,
                via,
                role: None,
                ancestry: Vec::new(),
            },
            basis: None,
            generation: by.current_generation,
            answer: answer.clone(),
            created_at: created.to_string(),
            not_after: not_after.to_string(),
            verified: true,
        };
        let approver = SigningKey::from_secret(seed).map_err(|e| e.0)?;
        let (id, sealed) =
            intent::seal_intent(&it, Some(&approver), ids, by).map_err(|e| e.to_string())?;
        self.cache.sent.insert(
            answer.clone(),
            Sent {
                list: list.to_string(),
                decision: d.id.clone(),
                at_ms: now_ms,
            },
        );
        // Sent answers are kept a week, as long as an intent is good for.
        self.cache
            .sent
            .retain(|_, s| now_ms - s.at_ms <= intent::INTENT_SECONDS * 1000);
        Ok((id, sealed.bytes, answer))
    }

    /// The answer `answer` was not taken by the registry: not shown Sent,
    /// so the person can answer again.
    pub fn unsent(&mut self, answer: &str) {
        self.cache.sent.remove(answer);
    }
}

/// A list record opened and held to its id, as `shared_lists` holds it:
/// the id the id key names for its project and key, every decision its own.
fn open_list(s: &Stored, ids: &IdKey, r: &Reader<'_>) -> Result<ListRecord, Refusal> {
    let opened = core::open(s, None, r)?;
    let record: ListRecord = opened.body()?;
    if opened.kind != Kind::List
        || ids.list(
            &ids.canonical_project(&record.list.project),
            &record.list.key,
        ) != s.id
    {
        return Err(Refusal::Unreadable(
            "it holds another list than its id names".into(),
        ));
    }
    if record
        .decisions
        .iter()
        .any(|d| d.project != record.list.project || d.list != record.list.key)
    {
        return Err(Refusal::Unreadable(
            "it holds a decision of another list".into(),
        ));
    }
    Ok(record)
}
