//! A session's status record (central state D3, R-CST-6): one record per
//! session, written only by the daemon hosting it, in place of that
//! machine's whole board. Its body is the session's A2A Task as the board
//! carried it (`status::Task`), the writing device and its publish time,
//! so a reader computes "quiet for" from the record's own publish time and
//! when it received it, never against its own clock (as boards, D6).
//!
//! Its id is `IdKey::session` of the session's id, so a session taken to
//! another machine keeps its record: the new host writes the next version,
//! chaining from the old host's. A reader holds the record to its id: one
//! whose Task is another session's, or whose device is not its signer, is
//! refused.

use super::{IdKey, Kind, Opened, Reader, RecordId, Refusal, Sealed, Stored, Write, Writer};
use crate::status::{Board, Task};
use serde::{Deserialize, Serialize};

/// A session record's body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    /// The writing device, hex: the record's signer.
    pub device: String,
    /// RFC 3339, the writing device's clock.
    pub published_at: String,
    pub task: Task,
}

impl SessionRecord {
    /// The record as a one-session board, which holds it to the board's
    /// bounds (`Board::check`, `Board::sanitise`).
    fn board(&self) -> Board {
        Board {
            device: self.device.clone(),
            published_at: self.published_at.clone(),
            sessions: vec![self.task.id.clone()],
            tasks: vec![self.task.clone()],
            load_history: Vec::new(),
        }
    }
}

/// `record` sealed as its session's record at `version`, replacing the
/// sealed bytes `previous` (none at the first), made harmless first as a
/// board is (`Board::sanitise`). Its device is the writer's.
pub fn seal_session(
    record: &SessionRecord,
    version: u64,
    previous: Option<&[u8]>,
    ids: &IdKey,
    by: &Writer<'_>,
) -> Result<(RecordId, Sealed), Refusal> {
    if record.device != by.device.to_string() {
        return Err(Refusal::Unreadable(
            "a session record is written only by its own device".into(),
        ));
    }
    let mut b = record.board();
    b.sanitise();
    let Some(task) = b.tasks.pop() else {
        return Err(Refusal::Unreadable(
            "a session record holds one session".into(),
        ));
    };
    let record = SessionRecord {
        task,
        ..record.clone()
    };
    record.board().check().map_err(Refusal::Unreadable)?;
    let body = serde_json::to_vec(&record).expect("a session record encodes");
    let id = ids.session(&record.task.id);
    super::seal(
        &Write {
            kind: Kind::Session,
            id,
            version,
            previous,
            body: &body,
        },
        by,
    )
    .map(|s| (id, s))
}

/// The session record `stored`, opened against the reader's pin for it and
/// held to its id and its signer: the session the id key names it by, the
/// device that signed it, within a board's bounds.
pub fn open_session(
    stored: &Stored,
    pin: Option<&super::Pin>,
    ids: &IdKey,
    r: &Reader<'_>,
) -> Result<(SessionRecord, Opened), Refusal> {
    open_session_checked(super::open(stored, pin, r)?, ids)
}

/// `open_session`'s, of a shared project's store: opened against its readers'
/// device lists, held to the project's id key (the projects spec, D28).
pub fn open_session_shared(
    stored: &Stored,
    pin: Option<&super::Pin>,
    ids: &IdKey,
    r: &super::SharedReader<'_>,
) -> Result<(SessionRecord, Opened), Refusal> {
    open_session_checked(super::open_shared(stored, pin, r)?, ids)
}

fn open_session_checked(opened: Opened, ids: &IdKey) -> Result<(SessionRecord, Opened), Refusal> {
    if opened.kind != Kind::Session {
        return Err(Refusal::Unreadable("it is not a session record".into()));
    }
    let record: SessionRecord = opened.body()?;
    if opened.id != ids.session(&record.task.id) {
        return Err(Refusal::Unreadable(
            "the record holds another session than its id names".into(),
        ));
    }
    if record.device != opened.signer.to_string() {
        return Err(Refusal::Unreadable(
            "the session record is about another device than its signer".into(),
        ));
    }
    record.board().check().map_err(Refusal::Unreadable)?;
    Ok((record, opened))
}
