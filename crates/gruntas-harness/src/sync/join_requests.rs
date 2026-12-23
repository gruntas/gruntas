//! A person asking to join a workspace, answered by an admin's running
//! server (the onboarding spec, R-ONB-34, D18). The invitee runs `gruntas
//! workspace join`, which asks the registry for a code; each of the
//! owner's and admins' hosts reads the request in its presence refresh
//! (`announce`), and one of them opens the invite pairing and shows its
//! code: `<person> (<email>) wants to join <workspace>. Tell them: <code>`.
//! The registry's one-pairing-per-invitee rule decides which; the others'
//! open is `pairing_open`, and they leave it be.
//!
//! **Nothing of the pairing changes.** The host runs the admin's side of
//! `gruntas workspace invite` as it is (`people::invite`): the code is made
//! here, SPAKE2 under the workspace member kind, one guess, ten minutes;
//! this device must be an admin on the list it pins, the asker a member by
//! the registry's word, and their code-holding device on the device list
//! whose root the pairing named. A request carries no key and opens
//! nothing, so a registry that forges one only makes an admin's machine
//! show a code the admin never tells anyone. Its name and email are the
//! registry's word, shown only once they pass the list's length and
//! refused-character rules (`pairing_code::fits`).
//!
//! **The code goes to the admin alone**: the platform's notifier on this
//! machine, never a file, a listing or an agent's command (D6, D16). The
//! admin's other machines are shown it too, so an admin at another one, or
//! whose server runs on a headless box, can tell them: it is relayed to
//! each machine-kind device on this device's verified chain, sealed to that
//! device and signed by this one, as a new machine's code is
//! (`pairing_code::seal_teammate`, R-ONB-14), and each shows it on its
//! own desktop (`introduce`). Never to another admin, and never under the
//! user key, which browsers hold.

use super::people::{self, Me, Timing};
use gruntas_api::Client;
use gruntas_api::clusters::JoinRequest;
use gruntas_client::device_chain::Chain;
use gruntas_client::e2e::{DeviceId, SigningKey};
use gruntas_client::pairing::PairingCode;
use gruntas_client::pairing_code::{self, TeammateNotice};
use gruntas_client::user_key::UserKeys;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many request ids taken up are remembered.
const KEEP: usize = 256;

/// How long before a request is looked at again after this host could not
/// read its own keys or list.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The longest email shown beside a code.
const MAX_EMAIL: usize = 254;

/// What an admin's host answers with: its keys, its verified device list,
/// and the workspace its key belongs to.
pub struct Admin {
    pub api: Client,
    pub chain: Chain,
    pub keys: UserKeys,
    pub epoch: u64,
    pub device: DeviceId,
    pub signing: SigningKey,
    pub user: String,
    /// What the people list calls this person.
    pub name: String,
    /// gruntas's home, where the pins are kept.
    pub home: PathBuf,
    pub workspace: String,
    pub workspace_name: String,
}

impl Admin {
    fn me(&self) -> Me<'_> {
        Me {
            api: &self.api,
            chain: &self.chain,
            epoch: self.epoch,
            device: self.device,
            signing: &self.signing,
            keys: &self.keys,
            user: self.user.clone(),
            name: self.name.clone(),
            home: &self.home,
        }
    }
}

/// Builds an `Admin`, the list brought up to date first. Blocking.
pub type Build = Box<dyn Fn() -> Result<Admin, String> + Send + Sync>;

/// Shows a line on the desktop: `introduce::desktop`, or a test's seam.
pub type Notify = Box<dyn Fn(&str) + Send + Sync>;

/// The line an admin's machine shows (R-ONB-34).
pub fn line(person: &str, email: &str, workspace: &str, code: &PairingCode) -> String {
    format!("{person} ({email}) wants to join {workspace}. Tell them: {code}")
}

/// Relays a teammate's code to `a`'s person's other machines, sealed to
/// each and signed by this device. A relay that fails costs only their
/// notification.
fn relay(a: &Admin, pairing: &gruntas_api::sync::Pairing, notice: TeammateNotice) {
    let records: Vec<(String, Vec<u8>)> = pairing_code::recipients(&a.chain, a.device)
        .iter()
        .filter_map(|to| {
            pairing_code::seal_teammate(&notice, (a.device, &a.signing), to)
                .ok()
                .map(|r| (to.id().to_string(), r))
        })
        .collect();
    if records.is_empty() {
        return;
    }
    if let Err(e) = a.api.relay_pairing_code(&pairing.id, &records) {
        eprintln!(
            "gruntas: the code for {} could not be relayed to your other machines: {}",
            notice.name,
            super::announce::words(&e)
        );
    }
}

/// The requests this host answers, one at a time.
pub struct Joins {
    build: Build,
    timing: Timing,
    notify: Notify,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    handled: VecDeque<String>,
    busy: bool,
    retry_at: Option<Instant>,
}

/// How one answer ended.
enum Over {
    /// Taken up, whatever came of it.
    Done,
    /// This host could not read its own keys: looked at again later.
    Retry,
}

impl Joins {
    pub fn new(build: Build) -> Arc<Joins> {
        Joins::notifying(
            build,
            Timing::default(),
            Box::new(super::introduce::desktop),
        )
    }

    /// With `notify` in place of the desktop's notifier, and a test's timing.
    pub fn notifying(build: Build, timing: Timing, notify: Notify) -> Arc<Joins> {
        Arc::new(Joins {
            build,
            timing,
            notify,
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The requests a presence refresh carried: the first not taken up is
    /// answered on a thread of its own, unless one is under way.
    pub fn deliver(self: &Arc<Self>, requests: &[JoinRequest]) {
        let request = {
            let mut s = self.lock();
            if s.busy || s.retry_at.is_some_and(|at| Instant::now() < at) {
                return;
            }
            let Some(r) = requests
                .iter()
                .find(|r| !r.id.is_empty() && !s.handled.contains(&r.id))
            else {
                return;
            };
            s.busy = true;
            r.clone()
        };
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name("gruntas-join-request".into())
            .spawn(move || this.run(&request));
        if spawned.is_err() {
            self.lock().busy = false;
        }
    }

    fn run(&self, request: &JoinRequest) {
        let over = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.drive(request)))
            .unwrap_or(Over::Done);
        let mut s = self.lock();
        s.busy = false;
        match over {
            Over::Retry => s.retry_at = Some(Instant::now() + RETRY_AFTER),
            Over::Done => {
                s.retry_at = None;
                s.handled.push_back(request.id.clone());
                while s.handled.len() > KEEP {
                    s.handled.pop_front();
                }
            }
        }
    }

    fn drive(&self, request: &JoinRequest) -> Over {
        let a = match (self.build)() {
            Ok(a) => a,
            Err(e) => {
                eprintln!(
                    "gruntas: someone asked to join your workspace, and this machine could not read its keys: {e}"
                );
                return Over::Retry;
            }
        };
        // Only the workspace this machine's key belongs to.
        if request.workspace != a.workspace {
            return Over::Done;
        }
        // The registry's word on who they are, as `workspace invite` takes
        // it; a registry that did not answer is asked again later.
        let members = match a.api.members(&a.workspace) {
            Ok(m) => m,
            Err(e) => {
                eprintln!(
                    "gruntas: someone asked to join {}, and the registry did not say who: {}",
                    a.workspace,
                    super::announce::words(&e)
                );
                return Over::Retry;
            }
        };
        let Some(member) = members
            .into_iter()
            .find(|m| !m.user_id.is_empty() && m.user_id == request.user)
        else {
            return Over::Done;
        };
        // Someone already on the list is answered too, as `workspace invite`
        // answers them: their code-holding device is handed the pin again (a
        // new machine of theirs, a pin never kept). The registry delivers a
        // request no more once a pairing has opened for it.
        let called = if member.name.is_empty() {
            member.email.clone()
        } else {
            member.name.clone()
        };
        let shown = |s: &str, max: usize| pairing_code::fits(s, max) && !s.starts_with('-');
        if !shown(&called, gruntas_client::pairing::MAX_NAME)
            || !shown(&member.email, MAX_EMAIL)
            || !shown(&a.workspace_name, gruntas_client::pairing::MAX_NAME)
        {
            eprintln!(
                "gruntas: someone asked to join {} under a name or email that cannot be shown safely, so nothing was opened",
                a.workspace
            );
            return Over::Done;
        }
        let notify = &self.notify;
        let now = jiff::Timestamp::now().as_second().max(0) as u64;
        // Whatever comes of it, the request is answered: the registry
        // delivers it no more, and a person who asks again (a mistyped
        // code, a lapsed one) makes a new one.
        let show = |code: &PairingCode, pairing: &gruntas_api::sync::Pairing| {
            notify(&line(&called, &member.email, &a.workspace_name, code));
            let expires_at = pairing
                .expires_at
                .parse::<jiff::Timestamp>()
                .ok()
                .and_then(|t| u64::try_from(t.as_second()).ok())
                .filter(|&t| t > now)
                .unwrap_or(now + 10 * 60);
            relay(
                &a,
                pairing,
                TeammateNotice {
                    pairing: pairing.id.clone(),
                    name: called.clone(),
                    email: member.email.clone(),
                    workspace: a.workspace_name.clone(),
                    code: code.to_string(),
                    expires_at,
                },
            );
        };
        match people::invite_shown(&a.me(), &a.workspace, &member, show, &self.timing, now) {
            Ok(_) => eprintln!(
                "gruntas: {called} joined {}'s people list",
                a.workspace_name
            ),
            // Another of the admins' machines has it open, or this person is
            // no admin on the list: nothing was shown here.
            Err(r) => eprintln!(
                "gruntas: {called}'s request to join {} ended: {}",
                a.workspace_name, r.message
            ),
        }
        Over::Done
    }
}
