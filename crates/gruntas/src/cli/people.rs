//! `gruntas workspace`: the people of the workspace this key belongs to
//! (the clusters spec, R-CLU-2 to R-CLU-5, D27) — `invite`, `join`,
//! `people` and `admin`. What they do is `gruntas_harness::sync::people`;
//! here is this machine's keys, the registry's word on who is a member,
//! and the copy.

use super::sync::{keyed_client, keystore};
use super::Ctx;
use crate::output::Format;
use gruntas_api::clusters::Member;
use gruntas_api::{fail, Client, Error};
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, DeviceSigner, SigningKey};
use gruntas_client::pairing::PairingCode;
use gruntas_client::user_key::UserKeys;
use gruntas_harness::sync::people::{self, Me, Refused, State, Timing};
use serde_json::json;
use std::io::Write as _;
use std::path::PathBuf;

/// This machine's keys and the workspace its key belongs to.
pub(super) struct Held {
    pub client: Client,
    pub chain: Chain,
    pub keys: UserKeys,
    pub epoch: u64,
    pub device: DeviceId,
    pub signing: SigningKey,
    pub user: String,
    pub email: String,
    pub home: PathBuf,
    pub workspace: String,
    pub workspace_name: String,
}

impl Held {
    pub fn me(&self, name: &str) -> Me<'_> {
        Me { api: &self.client, chain: &self.chain, epoch: self.epoch, device: self.device, signing: &self.signing, keys: &self.keys, user: self.user.clone(), name: name.into(), home: &self.home }
    }

    pub fn members(&self) -> Result<Vec<Member>, Error> {
        self.client.members(&self.workspace)
    }

    /// The registry's role for this person, and the name it calls them.
    pub fn role_and_name(&self, members: &[Member]) -> (String, String) {
        let m = members.iter().find(|m| m.user_id == self.user);
        let name = m.map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.email.clone());
        (m.map(|m| m.role.clone()).unwrap_or_default(), name)
    }

    /// Opens the workspace's list (entry 0 for an owner's or admin's
    /// device, when there is none): what every command here reads.
    pub fn open(&self) -> Result<(State, Vec<Member>, String), Error> {
        let members = self.members()?;
        let (role, name) = self.role_and_name(&members);
        let state = people::open(&self.me(&name), &self.workspace, &role, now()).map_err(refusal)?;
        Ok((state, members, name))
    }
}

pub(super) fn now() -> u64 {
    jiff::Timestamp::now().as_second().max(0) as u64
}

pub(super) fn refusal(r: Refused) -> Error {
    fail(r.code, r.message)
}

/// This machine's keys, its verified device list, and its key's workspace.
pub(super) fn held(ctx: &Ctx, what: &str) -> Result<Held, Error> {
    let store = keystore(ctx)?;
    let setup_first = || fail("no_user_key", "this machine is not on your device list yet — set sync up with `gruntas sync init`, or add it from another device with `gruntas sync join`");
    let device = store.device().map_err(|e| fail("sync_setup_failed", e))?.ok_or_else(setup_first)?;
    let signing = store.signing_key().map_err(|e| fail("sync_setup_failed", e))?;
    let copy = SigningKey::from_secret(&*signing.secret_bytes()).map_err(|e| fail("sync_setup_failed", e.0))?;
    let client = keyed_client(ctx, what)?.signed_by(DeviceSigner::new(device.id(), copy).shared());
    let (_, chain, keys) = super::pairing::current_list(&store, &client, &device)?;
    let epoch = client.device_list(None)?.epoch;
    let key = client.verify_key()?;
    Ok(Held {
        client,
        chain,
        keys,
        epoch,
        device: device.id(),
        signing,
        user: key.user_id,
        email: key.email,
        home: super::chain::home(ctx)?,
        workspace: key.workspace,
        workspace_name: if key.workspace_name.is_empty() { "this workspace".into() } else { key.workspace_name },
    })
}

/// The member `who` names: an email, a name or a user id. An email that is
/// not a member yet is invited first, as the dashboard's invite does.
pub(super) fn member(h: &Held, members: &[Member], who: &str) -> Result<Member, Error> {
    let found = members.iter().find(|m| m.email.eq_ignore_ascii_case(who) || m.user_id == who || m.name.eq_ignore_ascii_case(who));
    match found {
        Some(m) => Ok(m.clone()),
        None if who.contains('@') => h.client.invite_member(&h.workspace, who),
        None => Err(fail("no_such_member", format!("{who} isn't a member of {} — invite them by email: gruntas workspace invite <email>", h.workspace_name))),
    }
}

thread_local! {
    /// Set by `gruntas_invite` on the thread it runs an invite on, once it
    /// has checked that a person attends its session: never by a command
    /// line, so a shell can't skip the terminal's check.
    pub(super) static AGENT_ATTENDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `gruntas workspace invite <email | person>`: an admin's code for them.
pub(super) fn invite(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let [who] = args else { return Err(fail("bad_argument", "usage: gruntas workspace invite <email | person>")) };
    if !AGENT_ATTENDED.with(std::cell::Cell::get) {
        super::chain::need_person(ctx, "`gruntas workspace invite` shows a code that lets someone onto your workspace's people list", false)?;
    }
    let h = held(ctx, "`gruntas workspace invite`")?;
    let (_, members, name) = h.open()?;
    let m = member(&h, &members, who)?;
    let called = if m.name.is_empty() { m.email.clone() } else { m.name.clone() };
    let (ws_name, stderr) = (h.workspace_name.clone(), &mut ctx.io.stderr);
    let list = people::invite(&h.me(&name), &h.workspace, &m, |code| {
        let _ = writeln!(stderr, "{}", people::invite_line(&called, code, &ws_name));
        let _ = stderr.flush();
    }, &Timing::default(), now())
    .map_err(refusal)?;
    let summary = format!("{called} is on {}'s people list.", h.workspace_name);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "workspace": h.workspace, "user": m.user_id, "seq": list.head().seq }), summary)
}

/// `gruntas workspace join <code> [<workspace>]`: the invitee's side.
pub(super) fn join(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (typed, ws) = match args {
        [c] => (c, None),
        [c, w] => (c, Some(w.as_str())),
        _ => return Err(fail("bad_argument", "usage: gruntas workspace join <code> [<workspace>]")),
    };
    let code = PairingCode::parse(typed).ok_or_else(|| fail("bad_argument", "a code is 8 letters and digits, like K7Q2-M9XD — check it with the admin who gave it"))?;
    let h = held(ctx, "`gruntas workspace join`")?;
    let joined = people::join(&h.me(&h.email), code, ws, &Timing::default()).map_err(refusal)?;
    let name = if joined.workspace_name.is_empty() { joined.workspace.clone() } else { joined.workspace_name.clone() };
    let lines = people::joined_lines(&name, None);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{}\n{}", lines[0], lines[1]);
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "workspace": joined.workspace, "seq": joined.list.head().seq, "people": joined.list.people().len() }), lines[0].clone())
}

/// `gruntas workspace people`: the pinned list, and who hasn't joined.
pub(super) fn list(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(fail("bad_argument", "`gruntas workspace people` takes no arguments"));
    }
    let h = held(ctx, "`gruntas workspace people`")?;
    let (state, members, _) = h.open()?;
    let l = match &state {
        State::Pinned(l) => Some(l),
        _ => None,
    };
    let rows = people::rows(l, &members);
    let summary = match &state {
        State::Pinned(l) => format!("{} on {}'s people list, {} not joined yet.", l.people().len(), h.workspace_name, rows.iter().filter(|r| !r.joined).count()),
        State::NotJoined => format!("You haven't joined {}'s people list yet — ask an admin for a code.", h.workspace_name),
        State::NoList => format!("{} has no people list yet — an owner's or admin's machine starts it.", h.workspace_name),
    };
    if ctx.format == Format::Human {
        let out = &mut ctx.io.stdout;
        for r in &rows {
            let role = if r.owner { "owner" } else if r.admin { "admin" } else if r.joined { "member" } else { people::NOT_JOINED };
            let clusters = if r.clusters.is_empty() { String::new() } else { format!("  {}", r.clusters.join(", ")) };
            let _ = writeln!(out, "{:<24} {role}{clusters}", r.name);
        }
        let _ = writeln!(out, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "workspace": h.workspace, "people": rows }), summary)
}

/// `gruntas workspace admin <person> on|off`: the owner's signed entry.
pub(super) fn admin(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (who, on) = match args {
        [who, on] if on == "on" => (who, true),
        [who, off] if off == "off" => (who, false),
        _ => return Err(fail("bad_argument", "usage: gruntas workspace admin <person> on|off")),
    };
    super::chain::need_person(ctx, "`gruntas workspace admin` changes who decides who's on your workspace's people list", false)?;
    let h = held(ctx, "`gruntas workspace admin`")?;
    let (_, members, name) = h.open()?;
    let user = members.iter().find(|m| m.email.eq_ignore_ascii_case(who) || m.name.eq_ignore_ascii_case(who)).map_or(who.clone(), |m| m.user_id.clone());
    let l = people::set_admin(&h.me(&name), &h.workspace, &user, on, now()).map_err(refusal)?;
    let summary = format!("{who} is {} on {}'s people list.", if on { "an admin" } else { "no longer an admin" }, h.workspace_name);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(ctx, json!({ "workspace": h.workspace, "seq": l.head().seq }), summary)
}
