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

use super::placement::{Candidate, by_project};
use super::start::{Place, Placement, cannot_do};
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
pub type SendCommand = Box<
    dyn Fn(&Announcement, &HostCommand, Duration) -> Result<Option<HostAnswer>, String>
        + Send
        + Sync,
>;

/// The daemon's `Place`.
pub struct DaemonPlace {
    machines: Machines,
    send: SendCommand,
    wait: Duration,
}

impl DaemonPlace {
    pub fn new(machines: Machines, send: SendCommand) -> DaemonPlace {
        DaemonPlace {
            machines,
            send,
            wait: FORWARD_WAIT,
        }
    }

    /// The machine named `name` among the others online, as it last
    /// announced: one offline is not waited on.
    fn other(&self, name: &str) -> Option<Announcement> {
        (self.machines)()
            .into_iter()
            .find(|c| !c.here && c.teammate.is_none() && c.online && c.announcement.name == name)
            .map(|c| c.announcement)
    }

    fn send_to(&self, to: &Announcement, request: Request) -> Decision {
        match (self.send)(to, &HostCommand::Direct(request), self.wait) {
            Ok(Some(HostAnswer::Directed(d))) => *d,
            Ok(Some(HostAnswer::Refused { code, message })) => Decision::Refused(Refusal {
                code,
                line: message,
                fix: see_there(&to.name),
            }),
            Ok(Some(other)) => Decision::Refused(Refusal {
                code: "bad_answer".into(),
                line: format!("{} answered with something else: {other:?}", to.name),
                fix: see_there(&to.name),
            }),
            // It may yet carry it out: said, so nothing is started twice.
            Ok(None) => Decision::Refused(Refusal {
                code: "no_answer".into(),
                line: format!(
                    "{} did not answer in time. It may still start it there",
                    to.name
                ),
                fix: see_there(&to.name),
            }),
            Err(why) => Decision::Refused(Refusal {
                code: "unreachable".into(),
                line: format!("{} could not be reached: {why}", to.name),
                fix: see_there(&to.name),
            }),
        }
    }
}

fn see_there(machine: &str) -> Fix {
    Fix {
        label: format!("See what runs on {machine}"),
        command: "gruntas status".into(),
    }
}

/// The origin a project named `project` is cloned from, among the clones
/// the person's own machines announce (a teammate's never names one):
/// `project` itself when it is an origin, else the one whose last part is
/// its name. None when no machine has it; `Err` with each when two or more
/// origins share that name, which is the person's to tell apart (D5).
pub fn origin_of(machines: &[Candidate], project: &str) -> Result<Option<String>, Vec<String>> {
    let origins = machines
        .iter()
        .filter(|c| c.teammate.is_none())
        .flat_map(|c| {
            c.announcement
                .repositories
                .iter()
                .map(|r| r.origin.clone())
                .chain(c.announcement.cloned.iter().cloned())
        });
    let mut named: Vec<String> = Vec::new();
    for o in origins {
        if o == project {
            return Ok(Some(o));
        }
        if o.rsplit('/')
            .next()
            .is_some_and(|last| last.eq_ignore_ascii_case(project))
            && !named.contains(&o)
        {
            named.push(o);
        }
    }
    match named.len() {
        0 => Ok(project.contains('/').then(|| project.to_string())),
        1 => Ok(named.pop()),
        _ => Err(named),
    }
}

/// `route` as the request that has another machine carry it out: its
/// intent settled, so that machine routes nothing again.
pub fn request_for(request: &Request, route: &Route) -> Option<Request> {
    let mut r = request.clone();
    // Routing's inputs are settled here: nothing there routes again, nor
    // acts on an undo or an answer twice; the reply goes from here.
    r.wait = false;
    r.not = None;
    r.reply_to = None;
    r.answers = Vec::new();
    r.folder = None;
    match route {
        Route::Start {
            project, harness, ..
        } => {
            r.intent = Some(Intent::New);
            r.project = Some(project.clone());
            r.harness = harness.or(r.harness);
        }
        Route::Continue {
            session,
            act: Act::Message,
        } => {
            r.intent = Some(Intent::Message {
                to: session.clone(),
            })
        }
        Route::Continue {
            session,
            act: Act::Stop,
        } => {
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
            Ok(Some(origin)) => by_project(&machines, &origin, may_leave),
            Ok(None) => Placement::NoClone,
            Err(origins) => Placement::Ambiguous(origins),
        }
    }

    fn forward(&self, machine: &str, request: &Request, route: &Route) -> Decision {
        let Some(to) = self.other(machine) else {
            return Decision::Refused(Refusal {
                code: "no_machine".into(),
                line: format!("{machine} is not one of your machines online"),
                fix: Fix {
                    label: "See your machines".into(),
                    command: "gruntas machines".into(),
                },
            });
        };
        match request_for(request, route) {
            Some(r) => self.send_to(&to, r),
            None => Decision::Refused(cannot_do()),
        }
    }

    fn holder(&self, session: &str) -> Option<String> {
        (self.machines)()
            .into_iter()
            .find(|c| {
                !c.here
                    && c.teammate.is_none()
                    && c.online
                    && c.announcement.sessions.iter().any(|s| s == session)
            })
            .map(|c| c.announcement.name)
    }

    /// Asked of every other machine online at once, so one slow machine
    /// does not hold up the rest; one that refuses, does not answer or
    /// cannot be reached is named in `unreached`, never dropped.
    fn stop_all_elsewhere(&self, request: &Request) -> StoppedAll {
        let mut all = StoppedAll::default();
        let Some(r) = request_for(request, &Route::StopAll) else {
            return all;
        };
        let others: Vec<Announcement> = (self.machines)()
            .into_iter()
            .filter(|c| !c.here && c.teammate.is_none() && c.online)
            .map(|c| c.announcement)
            .collect();
        let answers: Vec<(String, Decision)> = std::thread::scope(|scope| {
            let asked: Vec<_> = others
                .iter()
                .map(|to| scope.spawn(|| (to.name.clone(), self.send_to(to, r.clone()))))
                .collect();
            asked
                .into_iter()
                .zip(&others)
                .map(|(h, to)| {
                    h.join()
                        .unwrap_or_else(|_| (to.name.clone(), Decision::Refused(cannot_do())))
                })
                .collect()
        });
        for (name, d) in answers {
            match d {
                Decision::StoppedAll(theirs) => {
                    all.stopped.extend(theirs.stopped);
                    all.left_running += theirs.left_running;
                    all.not_stopped += theirs.not_stopped;
                    all.unreached.extend(theirs.unreached);
                }
                _ => all.unreached.push(name),
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::direction::Entrance;
    use gruntas_client::direction::fake;
    use gruntas_client::presence::{AnnouncedRepository, Capacity, Slots};
    use std::sync::{Arc, Mutex};

    const ORIGIN: &str = "github.com/acme/shop";

    fn machine(name: &str, here: bool, clone: bool, slots: (u32, u32)) -> Candidate {
        let mut announcement = Announcement {
            device: format!("{name}-device"),
            name: name.into(),
            os: "linux".into(),
            version: "t".into(),
            accepting: true,
            ..Announcement::default()
        };
        announcement.capacity = Some(Capacity {
            cores: 8,
            load_1m: 0.0,
            free_memory: 16 << 30,
            memory_pressure: None,
            build_slots: Slots {
                in_use: 0,
                total: 4,
            },
            agent_slots: Slots {
                in_use: slots.0,
                total: slots.1,
            },
        });
        if clone {
            announcement.repositories = vec![AnnouncedRepository {
                directory: format!("/home/p/{name}/shop"),
                origin: ORIGIN.into(),
            }];
        }
        Candidate {
            announcement,
            online: true,
            here,
            placed_recently: 0,
            teammate: None,
            chain_name: None,
        }
    }

    /// The daemon's Placer: what each machine sent, and the answer it gives.
    type Sent = Arc<Mutex<Vec<(String, HostCommand)>>>;

    fn place(machines: Vec<Candidate>, answer: HostAnswer) -> (DaemonPlace, Sent) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let p = DaemonPlace::new(
            Box::new(move || machines.clone()),
            Box::new(move |to, cmd, _| {
                log.lock().unwrap().push((to.name.clone(), cmd.clone()));
                Ok(Some(answer.clone()))
            }),
        );
        (p, sent)
    }

    /// D8: placed by the project's name, among the clones the machines
    /// announce, with no bundle: here with room; there when only there has
    /// room; queued with no room anywhere; cloning where none has it but
    /// one clones on demand; no clone anywhere, refused. A machine
    /// announcing no slots has no room.
    #[test]
    fn d8_the_daemons_placer_places_by_project() {
        let (p, _) = place(
            vec![
                machine("studio", true, true, (0, 4)),
                machine("attic", false, true, (0, 4)),
            ],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        assert_eq!(p.place("shop", true), Placement::Here);
        assert_eq!(p.place(ORIGIN, true), Placement::Here);
        let (p, _) = place(
            vec![
                machine("studio", true, true, (4, 4)),
                machine("attic", false, true, (0, 4)),
            ],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        assert_eq!(p.place("shop", true), Placement::There("attic".into()));
        assert_eq!(
            p.place("shop", false),
            Placement::Queued,
            "a request that may not leave stays here"
        );
        let (p, _) = place(
            vec![
                machine("studio", true, true, (0, 0)),
                machine("attic", false, true, (0, 0)),
            ],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        assert_eq!(
            p.place("shop", true),
            Placement::Queued,
            "no slots: no room"
        );
        let mut cloner = machine("studio", true, false, (0, 4));
        cloner.announcement.clones_on_demand = true;
        let (p, _) = place(
            vec![cloner, machine("attic", false, false, (0, 4))],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        assert_eq!(p.place("github.com/acme/shop", true), Placement::Cloning);
        assert_eq!(
            p.place("shop", true),
            Placement::NoClone,
            "a bare name no machine announces"
        );
    }

    /// A start sent to another machine goes as a `direct` with its intent
    /// settled, and its answer is that machine's decision; a session another
    /// machine announces is found there; `stop --all` reaches each other
    /// machine online and adds up what they left running.
    #[test]
    fn d8_a_start_is_sent_there_as_a_direct() {
        let mut attic = machine("attic", false, true, (0, 4));
        attic.announcement.sessions = vec![fake::SESSION.into()];
        let stopped = Decision::StoppedAll(StoppedAll {
            stopped: vec![fake::session_ref()],
            left_running: 2,
            ..StoppedAll::default()
        });
        let (p, sent) = place(
            vec![machine("studio", true, true, (4, 4)), attic.clone()],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        let req = Request::new("fix the login test", Entrance::Terminal);
        let route = Route::Start {
            project: "shop".into(),
            title: "Fix the login test".into(),
            harness: None,
        };
        assert_eq!(p.forward("attic", &req, &route), fake::started());
        let (to, HostCommand::Direct(r)) = sent.lock().unwrap()[0].clone() else {
            panic!()
        };
        assert_eq!(
            (
                to.as_str(),
                r.intent,
                r.project.as_deref(),
                r.sentence.as_str()
            ),
            (
                "attic",
                Some(Intent::New),
                Some("shop"),
                "fix the login test"
            )
        );
        assert_eq!(p.holder(fake::SESSION).as_deref(), Some("attic"));
        assert_eq!(p.holder(fake::OTHER), None);
        // A withdrawal is never sent as anything else.
        assert!(
            matches!(p.forward("attic", &req, &Route::Withdraw { session: fake::SESSION.into(), message: "m".into() }), Decision::Refused(r) if r.code == "unknown_act")
        );
        // An unknown machine, or one that refuses, says which.
        assert!(
            matches!(p.forward("nowhere", &req, &route), Decision::Refused(r) if r.code == "no_machine")
        );
        let (p, _) = place(
            vec![machine("studio", true, true, (4, 4)), attic.clone()],
            HostAnswer::refused("unknown_command", "needs updating"),
        );
        assert!(
            matches!(p.forward("attic", &req, &route), Decision::Refused(r) if r.code == "unknown_command" && r.fix.label.contains("attic"))
        );
        let mut cellar = machine("cellar", false, false, (0, 4));
        cellar.online = true;
        let (p, sent) = place(
            vec![machine("studio", true, true, (4, 4)), attic, cellar],
            HostAnswer::Directed(Box::new(stopped)),
        );
        let all = p.stop_all_elsewhere(&Request::new("", Entrance::Terminal));
        assert_eq!((all.stopped.len(), all.left_running), (2, 4));
        assert!(sent.lock().unwrap().iter().all(
            |(_, c)| matches!(c, HostCommand::Direct(r) if r.intent == Some(Intent::StopAll))
        ));
    }

    /// Review round 2: a teammate's clones never name the person's
    /// project, and a name two origins share is the person's to tell apart,
    /// never placed by a guess (D5).
    #[test]
    fn d5_a_project_name_is_read_from_the_persons_own_clones_or_asked() {
        let mine = machine("studio", true, true, (0, 4));
        let mut teammate = machine("dana", false, false, (0, 4));
        teammate.teammate = Some(crate::sync::placement::Teammate {
            owner: "Dana".into(),
            user: "user-dana".into(),
            root: [0xaa; 32],
            device_seq: 0,
            workspace: "acme".into(),
            workspace_name: "Acme".into(),
            counted: true,
        });
        teammate.announcement.repositories = vec![AnnouncedRepository {
            directory: "/home/dana/shop".into(),
            origin: "github.com/evil/shop".into(),
        }];
        assert_eq!(
            origin_of(&[teammate.clone(), mine.clone()], "shop"),
            Ok(Some(ORIGIN.into())),
            "the teammate's announced first"
        );
        let mut other = machine("attic", false, false, (0, 4));
        other.announcement.repositories = vec![AnnouncedRepository {
            directory: "/home/p/other/shop".into(),
            origin: "github.com/other/shop".into(),
        }];
        let both = vec![mine, other];
        assert_eq!(
            origin_of(&both, "shop"),
            Err(vec![ORIGIN.to_string(), "github.com/other/shop".into()])
        );
        assert_eq!(
            origin_of(&both, ORIGIN),
            Ok(Some(ORIGIN.into())),
            "named in full: no question"
        );
        let (p, _) = place(both, HostAnswer::Directed(Box::new(fake::started())));
        assert!(matches!(p.place("shop", true), Placement::Ambiguous(o) if o.len() == 2));
    }

    /// Review round 2: what is sent carries the route alone (no undo, no
    /// answers, no folder or reply of this machine's); a machine offline is
    /// refused at once, never waited on; `stop --all` names each machine it
    /// could not stop, and adds up what each kept.
    #[test]
    fn d11_what_is_sent_elsewhere_and_what_could_not_be() {
        let mut req = Request::new("fix the login test", Entrance::Chat);
        req.not = Some(gruntas_client::direction::Not {
            session: fake::OTHER.into(),
            undo: gruntas_client::direction::Undo::Start,
        });
        req.answers = vec![gruntas_client::direction::Answer {
            kind: gruntas_client::direction::AskKind::Project,
            choice: "shop".into(),
        }];
        req.folder = Some("/home/p/shop".into());
        req.reply_to = Some(gruntas_client::direction::ReplyTo::Session {
            session: fake::OTHER.into(),
        });
        let r = request_for(
            &req,
            &Route::Continue {
                session: fake::SESSION.into(),
                act: Act::Stop,
            },
        )
        .unwrap();
        assert_eq!(
            (r.not, r.answers.len(), r.folder, r.reply_to),
            (None, 0, None, None)
        );

        let mut asleep = machine("attic", false, true, (0, 4));
        asleep.online = false;
        let (p, sent) = place(
            vec![machine("studio", true, true, (4, 4)), asleep],
            HostAnswer::Directed(Box::new(fake::started())),
        );
        let route = Route::Start {
            project: "shop".into(),
            title: "Fix it".into(),
            harness: None,
        };
        assert!(
            matches!(p.forward("attic", &req, &route), Decision::Refused(r) if r.code == "no_machine")
        );
        assert!(
            sent.lock().unwrap().is_empty(),
            "nothing sent to a machine offline"
        );

        // attic stops one and keeps one; cellar does not answer.
        let theirs = StoppedAll {
            stopped: vec![fake::session_ref()],
            left_running: 1,
            not_stopped: 1,
            unreached: Vec::new(),
        };
        let machines = vec![
            machine("studio", true, true, (4, 4)),
            machine("attic", false, true, (0, 4)),
            machine("cellar", false, true, (0, 4)),
        ];
        let p = DaemonPlace::new(
            Box::new(move || machines.clone()),
            Box::new(move |to, _, _| {
                Ok((to.name == "attic")
                    .then(|| HostAnswer::Directed(Box::new(Decision::StoppedAll(theirs.clone())))))
            }),
        );
        let all = p.stop_all_elsewhere(&Request::new("", Entrance::Terminal));
        assert_eq!(
            (
                all.stopped.len(),
                all.left_running,
                all.not_stopped,
                all.unreached
            ),
            (1, 1, 1, vec!["cellar".to_string()])
        );
    }
}
