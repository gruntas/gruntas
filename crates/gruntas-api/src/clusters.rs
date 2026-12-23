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
//! - `GET  /v1/workspaces/{ws}/clusters` → `{"clusters": [{"name",
//!   "frozen"}]}`: the named clusters as the registry knows them beside
//!   their signed create entries (R-CLU-5a), each frozen when the
//!   workspace's plan no longer has named clusters (D14). Readable, not
//!   signed: a freeze only narrows access, so a machine takes it on the
//!   registry's word. A create entry posted on a plan without named
//!   clusters is `402 named_clusters_need_business`.
//!
//! - `POST /v1/workspaces/{ws}/devices/{device}/commands` `{"command":
//!   {"id", "sealed"}}`: a teammate's command to another member's machine
//!   (R-CLU-13), answered and read back as a host command is. It is
//!   delivered to the machine with two more fields, `workspace` and the
//!   sender's `user`: the registry's word, which the machine checks
//!   against its pinned people list and the sender's device list.
//! - `PUT  /v1/workspaces/{ws}/teammate_presence` `{"presence": {"sealed",
//!   "ttl"}}`: a shared machine's announcement to its teammates (CL05),
//!   sealed to their devices (`presence::seal_for_teammates`), for `ttl`
//!   seconds (10–120), by a member's device.
//! - `GET  /v1/workspaces/{ws}/teammate_presences` → `{"presences":
//!   [TeammatePresence]}`: each member's shared machine's, expired ones
//!   included, `online` by the registry's clock. Members only.
//!
//! A teammate's session hosted on a shared machine (R-CLU-14) is the
//! teammate's: published in their sessions, under the key their device
//! wrapped and the record signature their device made, which the request
//! carried (`gruntas_core::teammate::SessionGrant`). The machine writes it
//! as its holder, under `/v1/workspaces/{ws}/members/{user}` (`{user}` the
//! teammate), with its own key and its own device signature, the bodies
//! and answers exactly the person's own calls' (`Client::holder_for`):
//!
//! - `GET | PUT /sessions/{id}`: show it, create it (`wrapped_key`,
//!   `record_signature` and `signer` as the teammate's device made them,
//!   `sealed_index`), or write its index under the lease
//! - `POST | PUT | DELETE /sessions/{id}/lease`: acquire, renew, release
//! - `GET | POST /sessions/{id}/chunks`, `PUT …/chunks/{index}/finalization`
//! - `POST /sessions/{id}/images`, `PUT …/images/{name}/finalization`
//! - `POST /sessions/{id}/transports`, `PUT /transports/{slug}/finalization`
//! - `GET /transports/{slug}`: the job the task carries, which the
//!   teammate's device stored
//!
//! The registry's policy only: the caller's key and device are an active
//! member's of `{ws}`, `{user}` is another member of it, and the session
//! is stored as `{user}`'s, where their own devices read it with their
//! own calls. A relay ticket for the lease names the holder's device. The
//! holder's lease counts the machine toward `{user}`'s machine limit
//! (R-CLU-22). Anything else is `404`. The registry never sees the key:
//! what the machine seals opens under the teammate's user key alone.
//!
//! `Signed` is `{"bytes", "signature"}`, both hex.
//!
//! Joining the list by an admin's code (R-CLU-2) adds the registry's side
//! of it — membership, which protects no key, and the mailbox the two
//! people's devices pair through:
//!
//! - `GET  /v1/workspaces/{ws}/members` → `{"members": [Member]}`
//! - `POST /v1/workspaces/{ws}/invitations` `{"email"}` → `{"member"}`,
//!   by the owner or an admin (`403 not_an_admin`)
//! - `GET  /v1/workspaces/{ws}/device_lists/{user}` → a member's device
//!   list, shaped as the person's own read of theirs
//! - `POST /v1/workspaces/{ws}/invite_pairing` `{"invitee"}` → the
//!   pairing, by the owner or an admin; one live per invitee
//! - `GET  /v1/invite_pairings` → `{"invites": [Invite]}`, open ones
//!   waiting for the caller
//! - `GET | DELETE /v1/invite_pairings/{id}`, `PUT …/{id}/{step}`: the
//!   device pairing's steps and states, each call signed by a device
//!
//! The invitee starts it (the onboarding spec, R-ONB-34, D18): they ask,
//! and an admin's machine opens the pairing above and shows its code.
//!
//! - `GET  /v1/workspace_invitations` → `{"invitations": [Invitation]}`:
//!   the workspaces the caller is a member of by invitation, other than
//!   their own. The registry's word: whether they are on its people list
//!   is the caller's own pin to say.
//! - `POST /v1/workspaces/{ws}/join_requests` `{}`, by a member's device →
//!   `{"request": {"id", "expires_at"}}`: one live per workspace and
//!   person for ten minutes. Asked again, the same one, until an invite
//!   pairing opens for that person; after that, a new one.
//! - The presence refresh's answer carries `join_requests`
//!   (`[JoinRequest]`) to every device of the workspace's owner and
//!   admins, while the request lives and no invite pairing has opened for
//!   that person since it was made. It carries no key and opens nothing: an admin's device
//!   that answers it opens an invite pairing as above, and the code is
//!   made there.

use crate::client::{Client, hex};
use crate::error::Error;
use crate::sync::{DeviceList, Pairing, PairingDevice, PairingStep, hex_bytes, nullable};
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

/// A shared machine's announcement to its teammates, as the registry lists
/// it: the device, the owner it says it is (the reader checks that on
/// their device list), the sealed bytes, and whether it is live.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TeammatePresence {
    #[serde(default, deserialize_with = "nullable")]
    pub device: String,
    #[serde(default, deserialize_with = "nullable")]
    pub user: String,
    #[serde(default, deserialize_with = "hex_bytes")]
    pub sealed: Vec<u8>,
    #[serde(default, deserialize_with = "nullable")]
    pub updated_at: String,
    #[serde(default, deserialize_with = "nullable")]
    pub online: bool,
}

#[derive(Deserialize)]
struct TeammatePresences {
    #[serde(default)]
    presences: Vec<TeammatePresence>,
}

/// A named cluster as the registry knows it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Named {
    pub name: String,
    #[serde(default)]
    pub frozen: bool,
}

#[derive(Deserialize)]
struct NamedList {
    #[serde(default)]
    clusters: Vec<Named>,
}

/// A workspace member as the registry says: its word, which proves nothing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Member {
    /// The person, once one has signed in with the email.
    #[serde(default, deserialize_with = "nullable")]
    pub user_id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub email: String,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    /// `owner`, `admin` or `member`.
    #[serde(default, deserialize_with = "nullable")]
    pub role: String,
}

/// An invite pairing waiting for this person to join it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Invite {
    pub id: String,
    pub workspace: String,
    #[serde(default, deserialize_with = "nullable")]
    pub workspace_name: String,
    /// The inviting admin's user id.
    pub inviter: String,
    pub initiator_device: PairingDevice,
}

/// A workspace the caller was invited to, as the registry says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Invitation {
    pub workspace: String,
    #[serde(default, deserialize_with = "nullable")]
    pub workspace_name: String,
    /// Who to ask for a code: the admin who invited them, else the owner.
    #[serde(default, deserialize_with = "nullable")]
    pub admin: String,
}

#[derive(Deserialize)]
struct Invitations {
    #[serde(default)]
    invitations: Vec<Invitation>,
}

/// A person asking to join a workspace, as an admin's device reads it in
/// its presence refresh. Plaintext and the registry's word: a hint to show
/// beside a code once it passes the name rules, never a fact. What the
/// pairing binds is the user id, checked against the registry's members
/// and the person's device list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct JoinRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub id: String,
    #[serde(default, deserialize_with = "nullable")]
    pub workspace: String,
    #[serde(default, deserialize_with = "nullable")]
    pub workspace_name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub user: String,
    #[serde(default, deserialize_with = "nullable")]
    pub email: String,
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub expires_at: String,
}

#[derive(Deserialize)]
struct JoinRequestAnswer {
    request: JoinRequest,
}

#[derive(Deserialize)]
struct Members {
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Deserialize)]
struct MemberAnswer {
    member: Member,
}

#[derive(Deserialize)]
struct Invites {
    #[serde(default)]
    invites: Vec<Invite>,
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

    /// The named clusters as the registry knows them, frozen or not.
    pub fn named_clusters(&self, ws: &str) -> Result<Vec<Named>, Error> {
        Ok(self
            .get_as_device::<NamedList>(&path(ws, "clusters"))?
            .clusters)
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

    /// Publishes this shared machine's announcement to its teammates for
    /// `ttl_seconds`.
    pub fn put_teammate_presence(
        &self,
        ws: &str,
        sealed: &[u8],
        ttl_seconds: u64,
    ) -> Result<(), Error> {
        let body = json!({ "presence": { "sealed": hex(sealed), "ttl": ttl_seconds } });
        let (_, _): (serde_json::Value, u16) =
            self.call_as_device("PUT", &path(ws, "teammate_presence"), Some(body), 1, None)?;
        Ok(())
    }

    /// The workspace's shared machines' announcements to their teammates.
    pub fn teammate_presences(&self, ws: &str) -> Result<Vec<TeammatePresence>, Error> {
        Ok(self
            .get_as_device::<TeammatePresences>(&path(ws, "teammate_presences"))?
            .presences)
    }

    pub fn members(&self, ws: &str) -> Result<Vec<Member>, Error> {
        Ok(self.get_as_device::<Members>(&path(ws, "members"))?.members)
    }

    /// Makes `email` a member, as the dashboard's invite does. Sent once.
    pub fn invite_member(&self, ws: &str, email: &str) -> Result<Member, Error> {
        let (a, _): (MemberAnswer, u16) = self.call_as_device(
            "POST",
            &path(ws, "invitations"),
            Some(json!({ "email": email })),
            1,
            None,
        )?;
        Ok(a.member)
    }

    /// A co-member's whole device list, the registry's word until verified.
    /// A page of it from after `after`; `next` names the next.
    pub fn member_device_list(
        &self,
        ws: &str,
        user: &str,
        after: Option<u64>,
    ) -> Result<DeviceList, Error> {
        let p = path(
            ws,
            &format!("device_lists/{}", crate::client::slug_path(user)),
        );
        self.get_as_device(&after.map_or_else(|| p.clone(), |a| format!("{p}?after={a}")))
    }

    /// A command sealed to `device`, another member's machine, from this
    /// teammate's device (R-CLU-13): sent as `send_host_command` sends one
    /// to the person's own, and its answer read the same way
    /// (`host_command`). A device that is no other member's is `no_device`.
    pub fn send_teammate_command(
        &self,
        ws: &str,
        device: &str,
        id: &str,
        sealed: &[u8],
    ) -> Result<crate::sync::HostCommandState, Error> {
        let body = json!({ "command": { "id": id, "sealed": hex(sealed) } });
        let p = path(
            ws,
            &format!("devices/{}/commands", crate::client::slug_path(device)),
        );
        let (answer, _): (crate::sync::HostCommandAnswer, u16) =
            self.call_as_device("POST", &p, Some(body), 1, None)?;
        Ok(answer.command)
    }

    /// Opens an invite pairing for `invitee` from this admin's device. Once.
    pub fn open_invite_pairing(&self, ws: &str, invitee: &str) -> Result<Pairing, Error> {
        let (p, _): (Pairing, u16) = self.call_as_device(
            "POST",
            &path(ws, "invite_pairing"),
            Some(json!({ "invitee": invitee })),
            1,
            None,
        )?;
        Ok(p)
    }

    /// The workspaces this person was invited to (R-ONB-34).
    pub fn workspace_invitations(&self) -> Result<Vec<Invitation>, Error> {
        Ok(self
            .get_as_device::<Invitations>("/workspace_invitations")?
            .invitations)
    }

    /// Asks `ws`'s admins' machines for a code (R-ONB-34). Asked again
    /// while it lives, the same request.
    pub fn request_to_join(&self, ws: &str) -> Result<JoinRequest, Error> {
        let (a, _): (JoinRequestAnswer, u16) =
            self.call_as_device("POST", &path(ws, "join_requests"), Some(json!({})), 1, None)?;
        Ok(a.request)
    }

    /// The invite pairings waiting for this person to join.
    pub fn invite_pairings(&self) -> Result<Vec<Invite>, Error> {
        Ok(self.get_as_device::<Invites>("/invite_pairings")?.invites)
    }

    pub fn show_invite_pairing(&self, id: &str) -> Result<Pairing, Error> {
        self.get_as_device(&format!(
            "/invite_pairings/{}",
            crate::client::slug_path(id)
        ))
    }

    /// One step, sent once and never retried, as `pairing_step`.
    pub fn invite_pairing_step(
        &self,
        id: &str,
        step: PairingStep,
        message: &[u8],
    ) -> Result<Pairing, Error> {
        let (route, field) = step.route();
        let body = Some(json!({ "pairing": { field: hex(message) } }));
        let (p, _): (Pairing, u16) = self.call_as_device(
            "PUT",
            &format!("/invite_pairings/{}/{route}", crate::client::slug_path(id)),
            body,
            1,
            None,
        )?;
        Ok(p)
    }

    /// Ends an invite pairing for good.
    pub fn end_invite_pairing(&self, id: &str) -> Result<(), Error> {
        let url = format!(
            "{}/invite_pairings/{}",
            self.base_url,
            crate::client::slug_path(id)
        );
        self.request_signed("DELETE", &url, None, 1, None, Some(self.device_signer()?))
            .map(|_| ())
    }
}
