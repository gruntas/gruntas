//! A workspace's people list and its machines' cluster records (the
//! clusters spec, R-CLU-26): the wire contract gruntas/cloud's registry
//! and the stand-in (`gruntas-devregistry`, `clusters.rs`) both serve.
//! Both are opaque signed bytes here and to the registry; what they say
//! and how a reader checks them is `gruntas_core::people_list` and
//! `gruntas_core::cluster`. Every call is signed by this device.
//!
//! - `GET  /v1/workspaces/{ws}/people` → `{"entries": [Signed], "head":
//!   {"seq", "hash"} | null}`, oldest first.
//! - `POST /v1/workspaces/{ws}/people` `{"entries": [Signed]}`, the first
//!   chaining onto the head and each next onto the one before: `200
//!   {"head"}`, or `409 people_list_conflict` with the registry's head in
//!   `details.head`.
//! - `GET  /v1/workspaces/{ws}/cluster_records` → `{"records": [Signed]}`,
//!   the newest of each cluster and machine.
//! - `PUT  /v1/workspaces/{ws}/cluster_records` `{"record": Signed}`, at
//!   the revision after the stored one: `200 {"revision"}`, or `409
//!   record_conflict` with the stored one in `details.revision`.
//!
//! `Signed` is `{"bytes", "signature"}`, both hex.

use crate::client::{Client, hex};
use crate::error::Error;
use crate::sync::hex_bytes;
use serde::Deserialize;
use serde_json::json;

/// Bytes and the signature beside them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Signed {
    #[serde(deserialize_with = "hex_bytes")]
    pub bytes: Vec<u8>,
    #[serde(deserialize_with = "hex_bytes")]
    pub signature: Vec<u8>,
}

/// A people list's head as the registry says it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Head {
    pub seq: u64,
    #[serde(deserialize_with = "hex_bytes")]
    pub hash: Vec<u8>,
}

/// A workspace's people list as served.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PeopleList {
    #[serde(default)]
    pub entries: Vec<Signed>,
    pub head: Option<Head>,
}

#[derive(Deserialize)]
struct HeadAnswer {
    head: Option<Head>,
}

#[derive(Deserialize)]
struct Records {
    #[serde(default)]
    records: Vec<Signed>,
}

#[derive(Deserialize)]
struct Revision {
    revision: u64,
}

fn signed(bytes: &[u8], signature: &[u8]) -> serde_json::Value {
    json!({ "bytes": hex(bytes), "signature": hex(signature) })
}

fn path(ws: &str, what: &str) -> String {
    format!("/workspaces/{}/{what}", crate::client::slug_path(ws))
}

impl Client {
    pub fn people_list(&self, ws: &str) -> Result<PeopleList, Error> {
        self.get_as_device(&path(ws, "people"))
    }

    /// Appends `entries` (bytes, signature), sent once: a retry after a
    /// lost answer conflicts with its own write, so the caller reads the
    /// list again instead.
    pub fn append_people(
        &self,
        ws: &str,
        entries: &[(&[u8], &[u8])],
    ) -> Result<Option<Head>, Error> {
        let body =
            json!({ "entries": entries.iter().map(|(b, s)| signed(b, s)).collect::<Vec<_>>() });
        let (a, _): (HeadAnswer, u16) =
            self.call_as_device("POST", &path(ws, "people"), Some(body), 1, None)?;
        Ok(a.head)
    }

    pub fn cluster_records(&self, ws: &str) -> Result<Vec<Signed>, Error> {
        Ok(self
            .get_as_device::<Records>(&path(ws, "cluster_records"))?
            .records)
    }

    /// Writes a machine's cluster record; returns its revision. Sent once.
    pub fn put_cluster_record(
        &self,
        ws: &str,
        bytes: &[u8],
        signature: &[u8],
    ) -> Result<u64, Error> {
        let body = json!({ "record": signed(bytes, signature) });
        let (a, _): (Revision, u16) =
            self.call_as_device("PUT", &path(ws, "cluster_records"), Some(body), 1, None)?;
        Ok(a.revision)
    }
}
