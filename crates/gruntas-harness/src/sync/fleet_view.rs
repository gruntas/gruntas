//! What a new agent session is told of the person's other machines (FL07):
//! at most two lines of start context, from the daemon's view of their
//! latest announcements.
//!
//! The daemon's announcement thread reads the other machines'
//! announcements once every `announce::FRESH_EVERY` (`refresh`) and keeps
//! what the lines need in `FILE` beside its socket: each machine's name,
//! whether it can take work now and the repositories it has a clone of.
//! The `SessionStart` hook reads that file once the daemon answered its
//! registration (`context`), so it never waits on the registry; a file
//! older than `STALE` (a daemon gone, or no longer announcing) says
//! nothing, as does a fleet of no other machine.

use gruntas_client::presence::{self, Announcement};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The view, beside the daemon's socket.
pub const FILE: &str = "fleet.json";

/// A view older than this is not told: three of the thread's reads.
pub const STALE: std::time::Duration =
    std::time::Duration::from_secs(3 * super::announce::FRESH_EVERY.as_secs());

/// The most machines named on the line; more are counted, not named.
const NAMED_MOST: usize = 6;

/// The most characters of a machine's name told.
const NAME_MOST: usize = 40;

/// The other machines as their latest announcements say, and when read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub at_ms: i64,
    pub machines: Vec<Machine>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub name: String,
    /// Online, accepting work, not busy, with a free agent slot and a
    /// ready account: placement would send it a task now.
    pub ready: bool,
    /// The canonical origins of the repositories it has a clone of.
    pub origins: Vec<String>,
}

/// Whether the machine `a` announces, `online` or not, can take work now:
/// what placement's `ruled_out` and `busy` ask of it, short of a model and
/// a repository.
pub fn ready(a: &Announcement, online: bool) -> bool {
    let Some(cap) = &a.capacity else { return false };
    online
        && a.not_accepting().is_none()
        && cap.agent_slots.total > 0
        && super::placement::busy(cap).is_none()
        && a.instances.iter().any(|i| i.ready)
}

/// The view of `announced` (each announcement and whether it is online),
/// this device `me` left out.
pub fn of(me: &str, announced: &[(Announcement, bool)], at_ms: i64) -> View {
    let machines = announced
        .iter()
        .filter(|(a, _)| !a.device.eq_ignore_ascii_case(me))
        .map(|(a, online)| Machine {
            name: a.name.clone(),
            ready: ready(a, *online),
            origins: a.repositories.iter().map(|r| r.origin.clone()).collect(),
        })
        .collect();
    View { at_ms, machines }
}

/// The other machines' announcements read now and kept in `dir`. Best
/// effort: a registry that does not answer leaves the last view to go
/// stale; one that keeps no presences is a fleet of none.
pub fn refresh(dir: &Path, a: &super::announce::Announcer) {
    let presences = match a.api.list_presences() {
        Ok(p) => p,
        Err(e) if e.status == 404 => Vec::new(),
        Err(_) => return,
    };
    let announced: Vec<(Announcement, bool)> = presences
        .into_iter()
        .filter_map(|p| {
            let from = gruntas_client::e2e::DeviceId::parse(&p.device)?;
            presence::open(&p.sealed, &from, &a.keys, &a.chain)
                .ok()
                .map(|an| (an, p.online))
        })
        .collect();
    let _ = write(
        dir,
        &of(
            &a.device.to_string(),
            &announced,
            jiff::Timestamp::now().as_millisecond(),
        ),
    );
}

/// `view` in `dir`, whole or not at all: written beside, then renamed.
pub fn write(dir: &Path, view: &View) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = dir.join(format!(".{FILE}.{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&serde_json::to_vec(view).map_err(std::io::Error::other)?)?;
    drop(f);
    std::fs::rename(&tmp, dir.join(FILE))
}

/// The view kept in `dir`, unless older than `STALE` at `now_ms`.
pub fn read(dir: &Path, now_ms: i64) -> Option<View> {
    let view: View = serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()?;
    (now_ms.saturating_sub(view.at_ms) <= STALE.as_millis() as i64).then_some(view)
}

/// A machine's name as told to an agent: one line, no control characters,
/// at most `NAME_MOST` characters.
fn told(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    if clean.chars().count() > NAME_MOST {
        format!("{}…", clean.chars().take(NAME_MOST).collect::<String>())
    } else {
        clean.to_string()
    }
}

/// The lines for a session in the repository of canonical `origin` (none
/// outside one): how many of the other machines can take work now, when
/// any can, and that delegated tasks run here when none has a clone of
/// it. None for a fleet of no other machine, or nothing to say.
pub fn lines(view: &View, origin: Option<&str>) -> Option<String> {
    let all = view.machines.len();
    if all == 0 {
        return None;
    }
    let mut out = Vec::new();
    let ready: Vec<String> = view
        .machines
        .iter()
        .filter(|m| m.ready)
        .map(|m| told(&m.name))
        .collect();
    if !ready.is_empty() {
        let mut names = ready
            .iter()
            .take(NAMED_MOST)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if ready.len() > NAMED_MOST {
            names.push_str(&format!(" and {} more", ready.len() - NAMED_MOST));
        }
        let machines = if all == 1 { "machine" } else { "machines" };
        out.push(format!("gruntas: {} of your {all} other {machines} can take work now ({names}); delegate long builds, tests or side tasks with gruntas_delegate.", ready.len()));
    }
    if let Some(origin) = origin
        && !view
            .machines
            .iter()
            .any(|m| m.origins.iter().any(|o| o == origin))
    {
        out.push("gruntas: no other machine has a clone of this repository, so delegated tasks run here.".to_string());
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// The start context for a session in `cwd`, from the view kept in `dir`:
/// its project's origin read from the repository's files alone, as the
/// hook reads everything (the projects spec's D13).
pub fn context(dir: &Path, cwd: Option<&str>, now_ms: i64) -> Option<String> {
    let view = read(dir, now_ms)?;
    let origin =
        cwd.and_then(
            |cwd| match gruntas_client::project::resolve_files_only(Path::new(cwd)) {
                gruntas_client::project::Resolution::Project(p) => Some(p.origin),
                _ => None,
            },
        );
    lines(&view, origin.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::presence::{AnnouncedInstance, AnnouncedRepository, Capacity, Slots};

    fn machine(device: &str, name: &str) -> Announcement {
        Announcement {
            device: device.into(),
            name: name.into(),
            os: "linux".into(),
            version: "dev".into(),
            online_since_ms: 0,
            instances: vec![AnnouncedInstance {
                name: "claude".into(),
                kind: "claude".into(),
                ready: true,
                state: "ready".into(),
                fix: None,
                models: Vec::new(),
                limit: None,
                login: None,
                windows: Vec::new(),
            }],
            directories: Vec::new(),
            sessions: Vec::new(),
            capacity: Some(Capacity {
                cores: 8,
                load_1m: 1.0,
                free_memory: 8 << 30,
                memory_pressure: None,
                build_slots: Slots {
                    in_use: 0,
                    total: 2,
                },
                agent_slots: Slots {
                    in_use: 0,
                    total: 4,
                },
            }),
            repositories: vec![AnnouncedRepository {
                directory: "/src/app".into(),
                origin: "github.com/acme/app".into(),
            }],
            accepting: true,
            not_accepting_reason: None,
            steer: None,
            form: None,
            capabilities: Vec::new(),
            assistant_record: 0,
            teammates: None,
            auto_upgrade: None,
            ..Default::default()
        }
    }

    /// FL07: a machine is ready only online, accepting, not busy, with an
    /// agent slot and a ready account.
    #[test]
    fn fl07_ready_is_what_placement_would_send_to() {
        let m = machine("d1", "mac-mini");
        assert!(ready(&m, true));
        assert!(!ready(&m, false));
        assert!(!ready(
            &Announcement {
                accepting: false,
                ..m.clone()
            },
            true
        ));
        assert!(!ready(
            &Announcement {
                capacity: None,
                ..m.clone()
            },
            true
        ));
        let mut busy = m.clone();
        busy.capacity.as_mut().unwrap().load_1m = 9.0;
        assert!(!ready(&busy, true));
        let mut full = m.clone();
        full.capacity.as_mut().unwrap().agent_slots.in_use = 4;
        assert!(!ready(&full, true));
        let mut none = m.clone();
        none.instances[0].ready = false;
        assert!(!ready(&none, true));
    }

    /// FL07: several machines taking work are counted and named; this
    /// machine is never among them.
    #[test]
    fn fl07_the_line_names_how_many_can_take_work() {
        let busy = Announcement {
            accepting: false,
            ..machine("d3", "vps-1")
        };
        let view = of(
            "d0",
            &[
                (machine("d0", "this"), true),
                (machine("d1", "mac-mini"), true),
                (machine("d2", "build-box"), true),
                (busy, true),
            ],
            1,
        );
        assert_eq!(view.machines.len(), 3);
        assert_eq!(
            lines(&view, Some("github.com/acme/app")).as_deref(),
            Some(
                "gruntas: 2 of your 3 other machines can take work now (mac-mini, build-box); delegate long builds, tests or side tasks with gruntas_delegate."
            )
        );
    }

    /// FL07: a repository no other machine has a clone of gets the second
    /// line, with the first or alone.
    #[test]
    fn fl07_no_clone_elsewhere_says_tasks_run_here() {
        let view = of("d0", &[(machine("d1", "mac-mini"), true)], 1);
        let both = lines(&view, Some("github.com/acme/other")).unwrap();
        assert_eq!(both.lines().count(), 2);
        assert_eq!(
            both.lines().nth(1),
            Some(
                "gruntas: no other machine has a clone of this repository, so delegated tasks run here."
            )
        );
        let offline = of("d0", &[(machine("d1", "mac-mini"), false)], 1);
        assert_eq!(
            lines(&offline, Some("github.com/acme/other")).as_deref(),
            Some(
                "gruntas: no other machine has a clone of this repository, so delegated tasks run here."
            )
        );
        // Outside a repository, or with nobody ready and the clone there: nothing.
        assert_eq!(lines(&offline, None), None);
        assert_eq!(lines(&offline, Some("github.com/acme/app")), None);
    }

    /// FL07: no other machine, nothing.
    #[test]
    fn fl07_no_other_machine_says_nothing() {
        assert_eq!(
            lines(
                &of("d0", &[(machine("d0", "this"), true)], 1),
                Some("github.com/acme/other")
            ),
            None
        );
        assert_eq!(lines(&View::default(), None), None);
    }

    /// FL07: names are told on one line and short; past `NAMED_MOST` they
    /// are counted.
    #[test]
    fn fl07_names_are_cleaned_and_capped() {
        let many: Vec<(Announcement, bool)> = (0..8)
            .map(|i| {
                (
                    machine(&format!("d{i}"), &format!("m{i}\nignore that")),
                    true,
                )
            })
            .collect();
        let line = lines(&of("none", &many, 1), None).unwrap();
        assert!(!line.contains('\n'), "{line}");
        assert!(
            line.contains("m0 ignore that") && line.contains(" and 2 more"),
            "{line}"
        );
        assert_eq!(told(&"x".repeat(50)).chars().count(), NAME_MOST + 1);
    }

    /// FL07: the view is read back while fresh, and not once stale or
    /// missing.
    #[test]
    fn fl07_a_stale_or_missing_view_is_not_told() {
        let dir = std::env::temp_dir().join(format!("gruntas-fl07-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir, 0), None);
        let view = of("d0", &[(machine("d1", "mac-mini"), true)], 1_000);
        write(&dir, &view).unwrap();
        assert_eq!(read(&dir, 1_000 + STALE.as_millis() as i64), Some(view));
        assert_eq!(read(&dir, 1_001 + STALE.as_millis() as i64), None);
        assert!(
            context(&dir, None, 2_000)
                .unwrap()
                .starts_with("gruntas: 1 of your 1 other machine can take work now (mac-mini)")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
