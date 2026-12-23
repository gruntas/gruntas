//! `gruntas workspace`: the people of the workspace this key belongs to
//! (the clusters spec, R-CLU-2 to R-CLU-5, D27) — `invite`, `join`,
//! `people` and `admin`. What they do is `gruntas_harness::sync::people`;
//! here is this machine's keys, the registry's word on who is a member,
//! and the copy.

use super::Ctx;
use super::sync::{keyed_client, keystore};
use crate::output::Format;
use crate::output::problem::Problem;
use gruntas_api::clusters::Member;
use gruntas_api::{Client, Error, fail};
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
        Me {
            api: &self.client,
            chain: &self.chain,
            epoch: self.epoch,
            device: self.device,
            signing: &self.signing,
            keys: &self.keys,
            user: self.user.clone(),
            name: name.into(),
            home: &self.home,
        }
    }

    pub fn members(&self) -> Result<Vec<Member>, Error> {
        self.client.members(&self.workspace)
    }

    /// The registry's role for this person, and the name it calls them.
    pub fn role_and_name(&self, members: &[Member]) -> (String, String) {
        let m = members.iter().find(|m| m.user_id == self.user);
        let name = m
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| self.email.clone());
        (m.map(|m| m.role.clone()).unwrap_or_default(), name)
    }

    /// Opens the workspace's list (entry 0 for an owner's or admin's
    /// device, when there is none): what every command here reads.
    pub fn open(&self) -> Result<(State, Vec<Member>, String), Error> {
        let members = self.members()?;
        let (role, name) = self.role_and_name(&members);
        let state =
            people::open(&self.me(&name), &self.workspace, &role, now()).map_err(refusal)?;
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
    let setup_first = || -> Error {
        Problem::new("no_user_key", "This machine is not on your machine list yet")
            .why("Set sync up here, or run gruntas machines add on another machine and then gruntas here")
            .fix("Set sync up", "gruntas")
            .into()
    };
    let device = store
        .device()
        .map_err(|e| fail("sync_setup_failed", e))?
        .ok_or_else(setup_first)?;
    let signing = store
        .signing_key()
        .map_err(|e| fail("sync_setup_failed", e))?;
    let copy = SigningKey::from_secret(&*signing.secret_bytes())
        .map_err(|e| fail("sync_setup_failed", e.0))?;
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
        workspace_name: if key.workspace_name.is_empty() {
            "this workspace".into()
        } else {
            key.workspace_name
        },
    })
}

/// What this machine's server answers a request to join with, as an
/// admin's (R-ONB-34).
pub(super) fn answering_admin(
    ctx: &Ctx,
) -> Result<gruntas_harness::sync::join_requests::Admin, Error> {
    let h = held(ctx, "the server")?;
    let (_, name) = h.role_and_name(&h.members()?);
    Ok(gruntas_harness::sync::join_requests::Admin {
        api: h.client,
        chain: h.chain,
        keys: h.keys,
        epoch: h.epoch,
        device: h.device,
        signing: h.signing,
        user: h.user,
        name,
        home: h.home,
        workspace: h.workspace,
        workspace_name: h.workspace_name,
    })
}

/// The member `who` names: an email, a name or a user id. An email that is
/// not a member yet is invited first, as the dashboard's invite does.
pub(super) fn member(h: &Held, members: &[Member], who: &str) -> Result<Member, Error> {
    let found = members.iter().find(|m| {
        m.email.eq_ignore_ascii_case(who) || m.user_id == who || m.name.eq_ignore_ascii_case(who)
    });
    match found {
        Some(m) => Ok(m.clone()),
        None if who.contains('@') => h.client.invite_member(&h.workspace, who),
        None => Err(Problem::new(
            "no_such_member",
            format!("{who} isn't a member of {}", h.workspace_name),
        )
        .fix("Invite them by email", "gruntas workspace invite <email>")
        .into()),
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
    let [who] = args else {
        return Err(fail(
            "bad_argument",
            "usage: gruntas workspace invite <email | person>",
        ));
    };
    if !AGENT_ATTENDED.with(std::cell::Cell::get) {
        super::chain::need_person(
            ctx,
            "gruntas workspace invite shows a code that lets someone onto your workspace's people list",
            false,
        )?;
    }
    let h = held(ctx, "gruntas workspace invite")?;
    let (_, members, name) = h.open()?;
    let m = member(&h, &members, who)?;
    let called = if m.name.is_empty() {
        m.email.clone()
    } else {
        m.name.clone()
    };
    let (ws_name, stderr) = (h.workspace_name.clone(), &mut ctx.io.stderr);
    let list = people::invite(
        &h.me(&name),
        &h.workspace,
        &m,
        |code| {
            let _ = writeln!(stderr, "{}", people::invite_line(&called, code, &ws_name));
            let _ = stderr.flush();
        },
        &Timing::default(),
        now(),
    )
    .map_err(refusal)?;
    #[cfg(all(feature = "harness", unix))]
    super::project_share::welcome(ctx, &h.me(&name), &h.workspace);
    let summary = format!("{called} is on {}'s people list.", h.workspace_name);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "workspace": h.workspace, "user": m.user_id, "seq": list.head().seq }),
        summary,
    )
}

/// What `gruntas workspace join` is refused with when a code comes as an
/// argument (R-ONB-34): never one, so it stays out of shell history and
/// process lists.
pub(super) const CODE_NOT_AN_ARGUMENT: &str = "a code is never an argument. Run gruntas workspace join and type it when asked, or pipe it in: echo <code> | gruntas workspace join";

/// How long `gruntas workspace join` waits for an admin's machine to show
/// a code: the pairing's ten minutes at a terminal, and at most 90 seconds
/// off one (the onboarding spec, D14).
fn code_wait(ctx: &Ctx) -> std::time::Duration {
    let secs = if ctx.io.stdin_tty && ctx.io.err_tty {
        10 * 60
    } else {
        90
    };
    std::time::Duration::from_secs(secs)
}

/// The code, typed at a prompt or one line on stdin: never an argument.
fn typed_code(ctx: &Ctx) -> Result<PairingCode, Error> {
    super::journey::record(super::journey::Event::Code);
    let typed = if ctx.io.stdin_tty && ctx.io.err_tty {
        gruntas_client::Zeroizing::new(super::input::here::text(
            &crate::output::problem::Question::text("code", "Code"),
        )?)
    } else {
        // One line, and no more than a line's worth.
        super::input::piped(256, false)?
    };
    PairingCode::parse(&typed).ok_or_else(|| {
        fail(
            "bad_argument",
            "a code is 8 letters and digits, like K7Q2-M9XD. Check it with the admin who gave it",
        )
    })
}

/// The workspace to join: one with a code open for this person already (an
/// admin ran `gruntas workspace invite`), else one they were invited to and
/// hold no pin for, whose admins' machines are asked to show a code
/// (R-ONB-34). Waits until a code is open, and says whom to ask.
fn asked(ctx: &mut Ctx, h: &Held, ws: Option<&str>) -> Result<String, Error> {
    let open: Vec<String> = h
        .client
        .invite_pairings()?
        .into_iter()
        .map(|i| i.workspace)
        .filter(|w| ws.is_none_or(|ws| ws == w))
        .collect();
    if let [one] = open.as_slice() {
        return Ok(one.clone());
    }
    if open.len() > 1 {
        return Err(Problem::new(
            "several_invites",
            format!("Codes are open for you in {}", open.join(", ")),
        )
        .fix("Name one", "gruntas workspace join --workspace <id>")
        .into());
    }
    let invited: Vec<_> = h
        .client
        .workspace_invitations()?
        .into_iter()
        .filter(|i| {
            ws.is_none_or(|ws| ws == i.workspace)
                && people::local_pin(&h.home, &i.workspace).is_none()
        })
        .collect();
    let inv = match invited.as_slice() {
        [one] => one.clone(),
        [] => {
            return Err(fail(
                "no_invite",
                "no workspace you haven't joined has invited you. Ask an admin to invite you by email",
            ));
        }
        many => {
            let names: Vec<_> = many.iter().map(|i| i.workspace.as_str()).collect();
            return Err(Problem::new(
                "several_invites",
                format!("You're invited to {}", names.join(", ")),
            )
            .fix("Name one", "gruntas workspace join --workspace <id>")
            .into());
        }
    };
    h.client.request_to_join(&inv.workspace)?;
    let _ = writeln!(ctx.io.stderr, "{}", join_line(&inv));
    let _ = ctx.io.stderr.flush();
    let deadline = std::time::Instant::now() + code_wait(ctx);
    let _waited = super::journey::waiting();
    loop {
        if h.client
            .invite_pairings()?
            .iter()
            .any(|i| i.workspace == inv.workspace)
        {
            return Ok(inv.workspace);
        }
        if std::time::Instant::now() > deadline {
            let who = if inv.admin.is_empty() {
                "an admin".to_string()
            } else {
                super::sync::printable(&inv.admin)
            };
            return Err(Problem::new("no_code_yet", format!("No machine of {who}'s has shown a code yet"))
                .why(format!("Run gruntas workspace join again once their gruntas is running, or ask them to run gruntas workspace invite {}", h.email))
                .fix("Once it runs", "gruntas workspace join")
                .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// What the invitee reads, on the end screen and while they wait
/// (R-ONB-34).
pub(super) fn join_line(inv: &gruntas_api::clusters::Invitation) -> String {
    // The registry's words, shown as text and never as terminal codes.
    let ws = super::sync::printable(if inv.workspace_name.is_empty() {
        &inv.workspace
    } else {
        &inv.workspace_name
    });
    let who = if inv.admin.is_empty() {
        "an admin".to_string()
    } else {
        super::sync::printable(&inv.admin)
    };
    format!("→ {ws}: ask {who} for the code their gruntas is showing, then: gruntas workspace join")
}

/// The end screen's lines for the workspaces this person was invited to and
/// hasn't joined (R-ONB-34). Nothing when the registry does not answer
/// within two seconds: the screen is not held up by it.
pub(super) fn invited_lines(ctx: &Ctx) -> Vec<String> {
    let Ok(home) = super::chain::home(ctx) else {
        return Vec::new();
    };
    let signed = keystore(ctx).ok().and_then(|store| {
        let device = store.device().ok()??;
        let signing = store.signing_key().ok()?;
        Some(
            keyed_client(ctx, "the end screen")
                .ok()?
                .signed_by(DeviceSigner::new(device.id(), signing).shared())
                .deadline(std::time::Duration::from_secs(2)),
        )
    });
    let Some(client) = signed else {
        return Vec::new();
    };
    client
        .workspace_invitations()
        .unwrap_or_default()
        .iter()
        .filter(|i| people::local_pin(&home, &i.workspace).is_none())
        .map(join_line)
        .collect()
}

/// `gruntas workspace join [--workspace <id>]`: the invitee's side, the
/// code at a prompt or on stdin (R-CLU-2, R-ONB-34).
pub(super) fn join(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(fail("bad_argument", CODE_NOT_AN_ARGUMENT));
    }
    let h = held(ctx, "gruntas workspace join")?;
    let named = (!ctx.f.workspace.is_empty()).then(|| ctx.f.workspace.clone());
    let ws = asked(ctx, &h, named.as_deref())?;
    let code = typed_code(ctx)?;
    // Each step waits no longer than the code did (D14).
    let joined = people::join(
        &h.me(&h.email),
        code,
        Some(&ws),
        &Timing {
            wait: code_wait(ctx),
            ..Timing::default()
        },
    )
    .map_err(refusal)?;
    let name = if joined.workspace_name.is_empty() {
        joined.workspace.clone()
    } else {
        joined.workspace_name.clone()
    };
    let lines = people::joined_lines(&name, None);
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{}\n{}", lines[0], lines[1]);
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "workspace": joined.workspace, "seq": joined.list.head().seq, "people": joined.list.people().len() }),
        lines[0].clone(),
    )
}

/// `gruntas workspace people`: the pinned list, and who hasn't joined.
pub(super) fn list(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if !args.is_empty() {
        return Err(fail(
            "bad_argument",
            "gruntas workspace people takes no arguments",
        ));
    }
    let h = held(ctx, "gruntas workspace people")?;
    let (state, members, _) = h.open()?;
    let l = match &state {
        State::Pinned(l) => Some(l),
        _ => None,
    };
    let rows = people::rows(l, &members);
    let summary = match &state {
        State::Pinned(l) => format!(
            "{} on {}'s people list, {} not joined yet.",
            l.people().len(),
            h.workspace_name,
            rows.iter().filter(|r| !r.joined).count()
        ),
        State::NotJoined => format!(
            "You haven't joined {}'s people list yet. Ask an admin for a code.",
            h.workspace_name
        ),
        State::NoList => format!(
            "{} has no people list yet. An owner's or admin's machine starts it.",
            h.workspace_name
        ),
    };
    if ctx.format == Format::Human {
        let out = &mut ctx.io.stdout;
        for r in &rows {
            let role = if r.owner {
                "owner"
            } else if r.admin {
                "admin"
            } else if r.joined {
                "member"
            } else {
                people::NOT_JOINED
            };
            let clusters = if r.clusters.is_empty() {
                String::new()
            } else {
                format!("  {}", r.clusters.join(", "))
            };
            let _ = writeln!(out, "{:<24} {role}{clusters}", r.name);
        }
        let _ = writeln!(out, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "workspace": h.workspace, "people": rows }),
        summary,
    )
}

/// `gruntas workspace admin <person> on|off`: the owner's signed entry.
pub(super) fn admin(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let (who, on) = match args {
        [who, on] if on == "on" => (who, true),
        [who, off] if off == "off" => (who, false),
        _ => {
            return Err(fail(
                "bad_argument",
                "usage: gruntas workspace admin <person> on|off",
            ));
        }
    };
    super::chain::need_person(
        ctx,
        "gruntas workspace admin changes who decides who's on your workspace's people list",
        false,
    )?;
    let h = held(ctx, "gruntas workspace admin")?;
    let (_, _, name) = h.open()?;
    // By the name the signed list holds, never the registry's word for who
    // an email is.
    let l = people::set_admin(&h.me(&name), &h.workspace, who, on, now()).map_err(refusal)?;
    let summary = format!(
        "{who} is {} on {}'s people list.",
        if on { "an admin" } else { "no longer an admin" },
        h.workspace_name
    );
    if ctx.format == Format::Human {
        let _ = writeln!(ctx.io.stdout, "{summary}");
        return Ok(());
    }
    super::sessions::emit_data(
        ctx,
        json!({ "workspace": h.workspace, "seq": l.head().seq }),
        summary,
    )
}
