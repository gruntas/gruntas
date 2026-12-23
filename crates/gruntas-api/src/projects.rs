//! Sharing a project with its workspace (the projects spec, R-PRJ-21,
//! R-PRJ-22, R-PRJ-28, D23–D28): the wire contract gruntas/cloud's
//! registry (PC01) and the stand-in (`gruntas-devregistry`, `projects.rs`)
//! both serve. The project entries themselves are people-list entries
//! (`crate::clusters`); what they say is `gruntas_core::people_list` and
//! `gruntas_core::workspace_key`. Every call is signed by this device.
//!
//! - `GET  /v1/workspaces/{ws}/projects` → `{"plan": "free" | "pro" |
//!   "business", "projects": [{"id", "restricted"}]}`: the readable
//!   project record the registry keeps beside the opaque entries, read
//!   from the list's share, restrict and open entries, for its plan gates
//!   (D26). A share entry past Free's one shared project is `402
//!   shared_projects_need_pro`, a restrict entry below Business `402
//!   restricted_projects_need_business`. The registry's word, and only
//!   ever narrowing: a client checks it before signing a share.
//! - `PUT  /v1/workspaces/{ws}/workspace_keys/{generation}/{user}`
//!   `{"wrap": {"from", "sealed"}}`: the workspace key's generation
//!   wrapped to `user`'s devices by an admin's device `from`
//!   (`workspace_key::seal_to_person_devices`), replacing any before from
//!   that device: one wrap per (generation, user, sender), so two admins
//!   racing to make a generation never overwrite the one the list names.
//! - `GET  /v1/workspaces/{ws}/workspace_keys` → `{"wraps": [{"generation",
//!   "from", "sealed"}]}`: the caller's own, every generation.
//! - `PUT  /v1/workspaces/{ws}/projects/{project}/keys/{generation}/{user}`
//!   `{"wrap": {"from", "sealed"}}`: a shared project's key made again
//!   after a reader was taken away (PJ10), wrapped to one reader's devices
//!   by an admin's device `from` (`workspace_key::seal_rotation`): one wrap
//!   per (project, generation, user, sender), as the workspace key's.
//! - `GET  /v1/workspaces/{ws}/project_keys` → `{"wraps": [{"project",
//!   "generation", "from", "sealed"}]}`: the caller's own, every project
//!   and generation.
//! - `POST /v1/workspaces/{ws}/share_requests` `{"request": {"from",
//!   "sealed"}}` → `{"request": {"id"}}`: a member's request that an admin
//!   share a project, or sign their leaving a restricted one (PJ10),
//!   sealed to the admins' devices.
//! - `GET  /v1/workspaces/{ws}/share_requests` → `{"requests": [{"id",
//!   "user", "from", "sealed"}]}`, oldest first.
//! - `DELETE /v1/workspaces/{ws}/share_requests/{id}`: answered.
//! - `/v1/workspaces/{ws}/projects/{project}/state/…`: the shared
//!   project's own central store, the person's store's calls and contract
//!   (`crate::state`) under another path, read and written by any
//!   member's device (`Client::for_project`).

use crate::client::{Client, hex, slug_path};
use crate::error::Error;
use crate::sync::hex_bytes;
use serde::Deserialize;
use serde_json::json;

/// The registry's refusal of a share past Free's one shared project.
pub const NEED_PRO: &str = "shared_projects_need_pro";
/// The registry's refusal of a restriction below Business.
pub const NEED_BUSINESS: &str = "restricted_projects_need_business";

/// A shared project as the registry keeps it for its plan gates.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Listed {
    pub id: String,
    #[serde(default)]
    pub restricted: bool,
}

/// The workspace's plan and its shared projects, the registry's word.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Projects {
    pub plan: String,
    #[serde(default)]
    pub projects: Vec<Listed>,
}

/// A workspace key wrapped to this person.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Wrap {
    pub generation: u32,
    pub from: String,
    #[serde(deserialize_with = "hex_bytes")]
    pub sealed: Vec<u8>,
}

#[derive(Deserialize)]
struct Wraps {
    #[serde(default)]
    wraps: Vec<Wrap>,
}

/// A shared project's rotated key wrapped to this person.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectWrap {
    /// The project's id, hex.
    pub project: String,
    pub generation: u32,
    pub from: String,
    #[serde(deserialize_with = "hex_bytes")]
    pub sealed: Vec<u8>,
}

#[derive(Deserialize)]
struct ProjectWraps {
    #[serde(default)]
    wraps: Vec<ProjectWrap>,
}

/// A member's share request, as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Request {
    pub id: String,
    pub user: String,
    pub from: String,
    #[serde(deserialize_with = "hex_bytes")]
    pub sealed: Vec<u8>,
}

#[derive(Deserialize)]
struct Requests {
    #[serde(default)]
    requests: Vec<Request>,
}

#[derive(Deserialize)]
struct Filed {
    request: FiledId,
}

#[derive(Deserialize)]
struct FiledId {
    id: String,
}

fn path(ws: &str, what: &str) -> String {
    format!("/workspaces/{}/{what}", slug_path(ws))
}

impl Client {
    /// The workspace's plan and its shared projects.
    pub fn shared_projects(&self, ws: &str) -> Result<Projects, Error> {
        self.get_as_device(&path(ws, "projects"))
    }

    /// Puts generation `generation` of the workspace key, wrapped to
    /// `user`'s devices by `from`. Sent once.
    pub fn put_workspace_key(
        &self,
        ws: &str,
        generation: u32,
        user: &str,
        from: &str,
        sealed: &[u8],
    ) -> Result<(), Error> {
        let body = json!({ "wrap": { "from": from, "sealed": hex(sealed) } });
        let p = path(
            ws,
            &format!("workspace_keys/{generation}/{}", slug_path(user)),
        );
        let (_, _): (serde_json::Value, u16) =
            self.call_as_device("PUT", &p, Some(body), 1, None)?;
        Ok(())
    }

    /// The workspace key's generations wrapped to this person.
    pub fn workspace_keys(&self, ws: &str) -> Result<Vec<Wrap>, Error> {
        Ok(self
            .get_as_device::<Wraps>(&path(ws, "workspace_keys"))?
            .wraps)
    }

    /// Puts generation `generation` of shared project `project`'s key
    /// (hex), wrapped to `user`'s devices by `from`. Sent once.
    pub fn put_project_key(
        &self,
        ws: &str,
        project: &str,
        generation: u32,
        user: &str,
        from: &str,
        sealed: &[u8],
    ) -> Result<(), Error> {
        let body = json!({ "wrap": { "from": from, "sealed": hex(sealed) } });
        let p = path(
            ws,
            &format!(
                "projects/{}/keys/{generation}/{}",
                slug_path(project),
                slug_path(user)
            ),
        );
        let (_, _): (serde_json::Value, u16) =
            self.call_as_device("PUT", &p, Some(body), 1, None)?;
        Ok(())
    }

    /// The shared projects' rotated keys wrapped to this person.
    pub fn project_keys(&self, ws: &str) -> Result<Vec<ProjectWrap>, Error> {
        Ok(self
            .get_as_device::<ProjectWraps>(&path(ws, "project_keys"))?
            .wraps)
    }

    /// Files a share request sealed to the admins' devices; its id. Sent
    /// once.
    pub fn file_share_request(&self, ws: &str, from: &str, sealed: &[u8]) -> Result<String, Error> {
        let body = json!({ "request": { "from": from, "sealed": hex(sealed) } });
        let (a, _): (Filed, u16) =
            self.call_as_device("POST", &path(ws, "share_requests"), Some(body), 1, None)?;
        Ok(a.request.id)
    }

    pub fn share_requests(&self, ws: &str) -> Result<Vec<Request>, Error> {
        Ok(self
            .get_as_device::<Requests>(&path(ws, "share_requests"))?
            .requests)
    }

    /// Removes an answered share request.
    pub fn end_share_request(&self, ws: &str, id: &str) -> Result<(), Error> {
        let (_, _): (serde_json::Value, u16) = self.call_as_device(
            "DELETE",
            &path(ws, &format!("share_requests/{}", slug_path(id))),
            None,
            1,
            None,
        )?;
        Ok(())
    }
}
