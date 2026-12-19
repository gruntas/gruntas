//! The daemon's Placer for a start from a sentence (`super::start::Place`;
//! the Direction spec, D8, D19): which of the person's machines a
//! project's start goes to, and the way to another machine's start path.
//!
//! - **Placed by project, with no bundle** (`placement::by_project`): over
//!   the person's machines as they announce themselves, this one first,
//!   the project found among the clones they announce by its name. A
//!   machine with a trusted clone and room; else one with room that clones
//!   on demand (onboarding A08), which says it is cloning; else queued on
//!   one with a clone, which says so in U01's catalog line (`failure::queued`,
//!   naming the machine, D19). Room is the agent slots each announces
//!   (`placement::room_in`): one announcing none has none.
//! - **Sent there** as a `direct` (`HostCommand::Direct`): the route as the
//!   request's `intent`, so the machine that runs it routes nothing again,
//!   places it on itself (`Request::remote`), and asks its own start
//!   policy. The answer is its decision, or a refusal naming the machine.
//! - **Who holds a session**: the machine announcing it among its sessions.
//! - **`stop --all` elsewhere**: a `direct` stop-all to each other machine
//!   online, their stopped sessions and their person's own left running
//!   added up.
//!
//! Built by the daemon's action, which U11 installs: it hands this the
//! machines (`announce`'s own record for this one, the registry's for the
//! others) and the way to send a host command (`fleet::Registry`'s).

use super::placement::{by_project, Candidate};
use super::start::{cannot_do, Place, Placement};
use gruntas_client::direction::failure::{Fix, Refusal};
use gruntas_client::direction::hooks::Route;
use gruntas_client::direction::{Act, Decision, Intent, Request, StoppedAll};
use gruntas_client::host_command::{HostAnswer, HostCommand};
use gruntas_client::presence::Announcement;
use std::time::Duration;

/// How long another machine's start path is waited for: it answers once a
/// start's first turn has started, or at once when it queues or clones.
pub const FORWARD_WAIT: Duration = Duration::from_secs(60);

/// The person's machines, as placement reads them: this one (`here`) and
/// the others as they last announced.
pub type Machines = Box<dyn Fn() -> Vec<Candidate> + Send + Sync>;
/// Sends a host command to a machine and waits up to the duration for its
/// answer: none when it gave none; `Err` why it could not be sent.
pub type SendCommand = Box<dyn Fn(&Announcement, &HostCommand, Duration) -> Result<Option<HostAnswer>, String> + Send + Sync>;

/// The daemon's `Place`.
pub struct DaemonPlace {
    machines: Machines,
    send: SendCommand,
    wait: Duration,
}

impl DaemonPlace {
    pub fn new(machines: Machines, send: SendCommand) -> DaemonPlace {
        DaemonPlace { machines, send, wait: FORWARD_WAIT }
    }

    /// The machine named `name` among the others, as it last announced.
    fn other(&self, name: &str) -> Option<Announcement> {
        (self.machines)().into_iter().find(|c| !c.here && c.teammate.is_none() && c.announcement.name == name).map(|c| c.announcement)
    }

    fn send_to(&self, to: &Announcement, request: Request) -> Decision {
        match (self.send)(to, &HostCommand::Direct(request), self.wait) {
            Ok(Some(HostAnswer::Directed(d))) => *d,
            Ok(Some(HostAnswer::Refused { code, message })) => Decision::Refused(Refusal { code, line: message, fix: see_there(&to.name) }),
            Ok(Some(other)) => Decision::Refused(Refusal { code: "bad_answer".into(), line: format!("{} answered with something else: {other:?}", to.name), fix: see_there(&to.name) }),
            Ok(None) => Decision::Refused(Refusal { code: "no_answer".into(), line: format!("{} did not answer", to.name), fix: see_there(&to.name) }),
            Err(why) => Decision::Refused(Refusal { code: "unreachable".into(), line: format!("{} could not be reached: {why}", to.name), fix: see_there(&to.name) }),
        }
    }
}

fn see_there(machine: &str) -> Fix {
    Fix { label: format!("See what runs on {machine}"), command: "gruntas status".into() }
}

/// The origin a project named `project` is cloned from, among the clones
/// `machines` announce: `project` itself when it is an origin, else the
/// one whose last part is its name. None when no machine has it.
pub fn origin_of(machines: &[Candidate], project: &str) -> Option<String> {
    let origins = machines.iter().flat_map(|c| c.announcement.repositories.iter().map(|r| r.origin.clone()).chain(c.announcement.cloned.iter().cloned()));
    let mut named = None;
    for o in origins {
        if o == project {
            return Some(o);
        }
        if named.is_none() && o.rsplit('/').next().is_some_and(|last| last.eq_ignore_ascii_case(project)) {
            named = Some(o);
        }
    }
    named.or_else(|| project.contains('/').then(|| project.to_string()))
}

/// `route` as the request that has another machine carry it out: its
/// intent settled, so that machine routes nothing again.
pub fn request_for(request: &Request, route: &Route) -> Option<Request> {
    let mut r = request.clone();
    r.wait = false;
    match route {
        Route::Start { project, harness, .. } => {
            r.intent = Some(Intent::New);
            r.project = Some(project.clone());
            r.harness = harness.or(r.harness);
        }
        Route::Continue { session, act: Act::Message } => r.intent = Some(Intent::Message { to: session.clone() }),
        Route::Continue { session, act: Act::Stop } => {
            r.intent = Some(Intent::Stop);
            r.sentence = session.clone();
        }
        Route::StopAll => r.intent = Some(Intent::StopAll),
        // A withdrawal names a message only the machine holding it knows:
        // no intent carries it.
        Route::Continue { .. } | Route::Withdraw { .. } => return None,
    }
    Some(r)
}

impl Place for DaemonPlace {
    fn place(&self, project: &str, may_leave: bool) -> Placement {
        let machines = (self.machines)();
        match origin_of(&machines, project) {
            Some(origin) => by_project(&machines, &origin, may_leave),
            None => Placement::NoClone,
        }
    }

    fn forward(&self, machine: &str, request: &Request, route: &Route) -> Decision {
        let Some(to) = self.other(machine) else {
            return Decision::Refused(Refusal { code: "no_machine".into(), line: format!("{machine} is not one of your machines online"), fix: Fix { label: "See your machines".into(), command: "gruntas machines".into() } });
        };
        match request_for(request, route) {
            Some(r) => self.send_to(&to, r),
            None => Decision::Refused(cannot_do()),
        }
    }

    fn holder(&self, session: &str) -> Option<String> {
        (self.machines)().into_iter().find(|c| !c.here && c.teammate.is_none() && c.online && c.announcement.sessions.iter().any(|s| s == session)).map(|c| c.announcement.name)
    }

    fn stop_all_elsewhere(&self, request: &Request) -> StoppedAll {
        let mut all = StoppedAll { stopped: Vec::new(), left_running: 0 };
        let Some(r) = request_for(request, &Route::StopAll) else { return all };
        for c in (self.machines)().into_iter().filter(|c| !c.here && c.teammate.is_none() && c.online) {
            if let Decision::StoppedAll(theirs) = self.send_to(&c.announcement, r.clone()) {
                all.stopped.extend(theirs.stopped);
                all.left_running += theirs.left_running;
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::fake;
    use gruntas_client::direction::Entrance;
    use gruntas_client::presence::{AnnouncedRepository, Capacity, Slots};
    use std::sync::{Arc, Mutex};

    const ORIGIN: &str = "github.com/acme/shop";

    fn machine(name: &str, here: bool, clone: bool, slots: (u32, u32)) -> Candidate {
        let mut announcement = Announcement { device: format!("{name}-device"), name: name.into(), os: "linux".into(), version: "t".into(), accepting: true, ..Announcement::default() };
        announcement.capacity = Some(Capacity { cores: 8, load_1m: 0.0, free_memory: 16 << 30, memory_pressure: None, build_slots: Slots { in_use: 0, total: 4 }, agent_slots: Slots { in_use: slots.0, total: slots.1 } });
        if clone {
            announcement.repositories = vec![AnnouncedRepository { directory: format!("/home/p/{name}/shop"), origin: ORIGIN.into() }];
        }
        Candidate { announcement, online: true, here, placed_recently: 0, teammate: None, chain_name: None }
    }

    /// The daemon's Placer: what each machine sent, and the answer it gives.
    type Sent = Arc<Mutex<Vec<(String, HostCommand)>>>;

    fn place(machines: Vec<Candidate>, answer: HostAnswer) -> (DaemonPlace, Sent) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let p = DaemonPlace::new(Box::new(move || machines.clone()), Box::new(move |to, cmd, _| {
            log.lock().unwrap().push((to.name.clone(), cmd.clone()));
            Ok(Some(answer.clone()))
        }));
        (p, sent)
    }

    /// D8: placed by the project's name, among the clones the machines
    /// announce, with no bundle: here with room; there when only there has
    /// room; queued with no room anywhere; cloning where none has it but
    /// one clones on demand; no clone anywhere, refused. A machine
    /// announcing no slots has no room.
    #[test]
    fn d8_the_daemons_placer_places_by_project() {
        let (p, _) = place(vec![machine("studio", true, true, (0, 4)), machine("attic", false, true, (0, 4))], HostAnswer::Directed(Box::new(fake::started())));
        assert_eq!(p.place("shop", true), Placement::Here);
        assert_eq!(p.place(ORIGIN, true), Placement::Here);
        let (p, _) = place(vec![machine("studio", true, true, (4, 4)), machine("attic", false, true, (0, 4))], HostAnswer::Directed(Box::new(fake::started())));
        assert_eq!(p.place("shop", true), Placement::There("attic".into()));
        assert_eq!(p.place("shop", false), Placement::Queued, "a request that may not leave stays here");
        let (p, _) = place(vec![machine("studio", true, true, (0, 0)), machine("attic", false, true, (0, 0))], HostAnswer::Directed(Box::new(fake::started())));
        assert_eq!(p.place("shop", true), Placement::Queued, "no slots: no room");
        let mut cloner = machine("studio", true, false, (0, 4));
        cloner.announcement.clones_on_demand = true;
        let (p, _) = place(vec![cloner, machine("attic", false, false, (0, 4))], HostAnswer::Directed(Box::new(fake::started())));
        assert_eq!(p.place("github.com/acme/shop", true), Placement::Cloning);
        assert_eq!(p.place("shop", true), Placement::NoClone, "a bare name no machine announces");
    }

    /// A start sent to another machine goes as a `direct` with its intent
    /// settled, and its answer is that machine's decision; a session another
    /// machine announces is found there; `stop --all` reaches each other
    /// machine online and adds up what they left running.
    #[test]
    fn d8_a_start_is_sent_there_as_a_direct() {
        let mut attic = machine("attic", false, true, (0, 4));
        attic.announcement.sessions = vec![fake::SESSION.into()];
        let stopped = Decision::StoppedAll(StoppedAll { stopped: vec![fake::session_ref()], left_running: 2 });
        let (p, sent) = place(vec![machine("studio", true, true, (4, 4)), attic.clone()], HostAnswer::Directed(Box::new(fake::started())));
        let req = Request::new("fix the login test", Entrance::Terminal);
        let route = Route::Start { project: "shop".into(), title: "Fix the login test".into(), harness: None };
        assert_eq!(p.forward("attic", &req, &route), fake::started());
        let (to, HostCommand::Direct(r)) = sent.lock().unwrap()[0].clone() else { panic!() };
        assert_eq!((to.as_str(), r.intent, r.project.as_deref(), r.sentence.as_str()), ("attic", Some(Intent::New), Some("shop"), "fix the login test"));
        assert_eq!(p.holder(fake::SESSION).as_deref(), Some("attic"));
        assert_eq!(p.holder(fake::OTHER), None);
        // A withdrawal is never sent as anything else.
        assert!(matches!(p.forward("attic", &req, &Route::Withdraw { session: fake::SESSION.into(), message: "m".into() }), Decision::Refused(r) if r.code == "unknown_act"));
        // An unknown machine, or one that refuses, says which.
        assert!(matches!(p.forward("nowhere", &req, &route), Decision::Refused(r) if r.code == "no_machine"));
        let (p, _) = place(vec![machine("studio", true, true, (4, 4)), attic.clone()], HostAnswer::refused("unknown_command", "needs updating"));
        assert!(matches!(p.forward("attic", &req, &route), Decision::Refused(r) if r.code == "unknown_command" && r.fix.label.contains("attic")));
        let mut cellar = machine("cellar", false, false, (0, 4));
        cellar.online = true;
        let (p, sent) = place(vec![machine("studio", true, true, (4, 4)), attic, cellar], HostAnswer::Directed(Box::new(stopped)));
        let all = p.stop_all_elsewhere(&Request::new("", Entrance::Terminal));
        assert_eq!((all.stopped.len(), all.left_running), (2, 4));
        assert!(sent.lock().unwrap().iter().all(|(_, c)| matches!(c, HostCommand::Direct(r) if r.intent == Some(Intent::StopAll))));
    }
}
