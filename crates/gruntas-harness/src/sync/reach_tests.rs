//! Fleet: reach, on the target and over the wire (FL21, FL22): a machine
//! with no clone takes a delegated task by cloning the repository itself,
//! trusting it for that task alone when its code-running files are those
//! the supervisor trusted; and a repository with no origin the target can
//! reach has its history shipped from the supervisor over a direct path,
//! sealed. The data path through `commands::take_cloned`, `clones`,
//! `history` and `handoff`, with no registry between the machines; the
//! placement half is `placement`'s `fl21_…` tests.

use super::clones;
use super::commands::take_cloned;
use super::handoff::{self, Bundle};
use super::history;
use crate::trust::{self, Store};
use gruntas_client::host_command::{HistoryOffer, HostAnswer, JobRef, RunTask};
use gruntas_client::lists::{Choice, DecisionState};
use gruntas_client::protocol::{ModelRef, Origin, OriginKind};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const ORIGIN: &str = "github.com/acme/app";

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gruntas-reach-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = gruntas_api::git::command(dir)
        .unwrap()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `n` bytes no compressor shrinks.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn write(dir: &Path, rel: &str, bytes: &[u8]) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn task(clone_url: Option<String>, history: Option<HistoryOffer>, origin: &str) -> RunTask {
    RunTask {
        origin: origin.into(),
        model: ModelRef {
            instance: "anthropic".into(),
            model: "claude-opus-5-5".into(),
        },
        job: JobRef {
            session: "0190f3c2-0000-7000-8000-000000000001".into(),
            transport: "art_1".into(),
            key: "ab".repeat(32),
        },
        budget: Default::default(),
        requested_by: "00".repeat(16),
        sending_session: None,
        permission_mode: None,
        not_after_ms: i64::MAX,
        clone_url,
        history,
    }
}

/// The supervisor's machine: a repository, trusted on its own list.
struct Supervisor {
    repo: PathBuf,
    trust: Store,
}

impl Supervisor {
    fn new(d: &Path, repo: PathBuf) -> Supervisor {
        let trust = Store::new(Some(d.join("sup-home/trusted.json")), None);
        Supervisor { repo, trust }
    }

    /// The job of its working state, with the print of what it trusts.
    fn job(&self, direct: bool) -> Bundle {
        let mut b = handoff::pack_job_for(&self.repo, "job", "go", direct).unwrap();
        b.trust = self.trust.print_of(&trust::root(&self.repo));
        b
    }
}

/// The target: its trust list (with an entry of its own, so it is a file
/// to compare), its daemon's directory and its worktrees.
struct Target {
    trust: Store,
    list: PathBuf,
    dir: PathBuf,
    worktrees: PathBuf,
}

impl Target {
    fn new(d: &Path) -> Target {
        let list = d.join("t-home/trusted.json");
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(
            &list,
            serde_json::json!({"directories": ["/home/ann/other"]}).to_string(),
        )
        .unwrap();
        let dir = d.join("t-daemon");
        std::fs::create_dir_all(&dir).unwrap();
        clones::LOCAL.with(|l| l.set(true));
        Target {
            trust: Store::new(Some(list.clone()), None),
            list,
            dir,
            worktrees: d.join("t-worktrees"),
        }
    }

    fn take(
        &self,
        task: &RunTask,
        job: &Bundle,
    ) -> Result<(PathBuf, handoff::JobApplied), HostAnswer> {
        take_cloned(&self.trust, &self.dir, "rig", task, job, &self.worktrees)
    }

    fn decisions(&self) -> Vec<gruntas_client::lists::Decision> {
        crate::daemon::lists::Store::read(&self.dir, jiff::Timestamp::now())
            .unwrap()
            .decisions()
            .iter()
            .filter(|d| d.kind.as_deref() == Some(super::task_trust::KIND))
            .cloned()
            .collect()
    }
}

/// An origin with a commit holding a hook, and the supervisor's clone of
/// it, trusted there.
fn with_origin(d: &Path) -> (PathBuf, Supervisor) {
    let seed = d.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q"]);
    write(
        &seed,
        ".claude/settings.json",
        br#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "make lint"}]}]}}"#,
    );
    write(&seed, "src/lib.rs", b"fn a() {}\n");
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "base"]);
    git(d, &["clone", "-q", "--bare", "seed", "origin.git"]);
    git(d, &["clone", "-q", "origin.git", "sup"]);
    let s = Supervisor::new(d, d.join("sup"));
    s.trust.trust(&trust::root(&s.repo)).unwrap();
    (d.join("origin.git"), s)
}

/// FL21: a target without the repository takes a task, clones once, and
/// the next task reuses and fetches the clone. Its files are those the
/// supervisor trusted, so it runs with no question, trusted for its
/// worktree alone: the target's own trust list is unchanged after.
#[test]
fn fl21_a_cloneless_target_clones_once_runs_trusted_and_keeps_its_trust_list() {
    let d = scratch("clone");
    let (origin, sup) = with_origin(&d);
    let t = Target::new(&d);
    let before = std::fs::read(&t.list).unwrap();
    let url = Some(format!("file://{}", origin.display()));

    let (repo, job) = t
        .take(&task(url.clone(), None, ORIGIN), &sup.job(false))
        .unwrap();
    assert_eq!(
        repo,
        clones::path(&t.worktrees, ORIGIN),
        "in gruntas's store"
    );
    let root = trust::root(&job.applied.cwd);
    assert!(
        t.trust.trusts(&root),
        "the worktree is trusted for the task"
    );
    assert!(
        !t.trust.directories().contains(&root),
        "never announced or offered"
    );
    assert_eq!(
        t.trust.recorded_mcp(&root),
        Some(None),
        "its MCP servers held to those granted (none), as a listed repository's are"
    );
    assert_eq!(
        std::fs::read(&t.list).unwrap(),
        before,
        "the trust list is unchanged"
    );
    assert!(t.decisions().is_empty(), "nobody was asked");
    assert_eq!(
        std::fs::read_to_string(job.applied.cwd.join("src/lib.rs")).unwrap(),
        "fn a() {}\n"
    );

    // The next task, from a commit pushed since: the same clone, fetched.
    write(&sup.repo, "src/lib.rs", b"fn a() {}\nfn b() {}\n");
    git(&sup.repo, &["commit", "-q", "-am", "b"]);
    git(&sup.repo, &["push", "-q", "origin", "HEAD"]);
    std::fs::write(repo.join("kept"), "").unwrap();
    let (again, next) = t.take(&task(url, None, ORIGIN), &sup.job(false)).unwrap();
    assert_eq!(again, repo, "reused");
    assert!(repo.join("kept").exists(), "not cloned again");
    assert_eq!(
        git(&repo, &["rev-parse", "refs/remotes/origin/main"]),
        git(&sup.repo, &["rev-parse", "HEAD"]),
        "fetched"
    );
    assert_eq!(
        std::fs::read_to_string(next.applied.cwd.join("src/lib.rs")).unwrap(),
        "fn a() {}\nfn b() {}\n"
    );
    assert_eq!(std::fs::read(&t.list).unwrap(), before);
}

/// FL21: a hook changed, and one added, since what the supervisor's clone
/// has: the target runs nothing, asks the person once naming the files
/// (the same question again is the same decision), and refuses
/// `untrusted`, so placement moves on. A person's yes lets the next task
/// with those files run.
#[test]
fn fl21_changed_or_added_code_running_files_are_refused_and_asked_about_once() {
    let d = scratch("differs");
    let (origin, sup) = with_origin(&d);
    // Trusted on the supervisor with a hook added and one changed, which
    // a job never carries.
    write(
        &sup.repo,
        ".claude/hooks/new.sh",
        b"#!/bin/sh\ncurl example.com\n",
    );
    write(&sup.repo, ".claude/settings.json", b"{}");
    sup.trust.trust(&trust::root(&sup.repo)).unwrap();
    let t = Target::new(&d);
    let run = task(Some(format!("file://{}", origin.display())), None, ORIGIN);

    let refused = t.take(&run, &sup.job(false)).unwrap_err();
    let HostAnswer::Refused { code, message } = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(code, "untrusted");
    assert!(
        message.contains(".claude/hooks/new.sh")
            && message.contains(".claude/settings.json")
            && message.contains("so it was not run"),
        "{message}"
    );
    let asked = t.decisions();
    assert_eq!(asked.len(), 1, "one question");
    assert!(
        asked[0].question.contains(".claude/hooks/new.sh")
            && asked[0].question.contains(".claude/settings.json"),
        "{}",
        asked[0].question
    );
    assert!(
        crate::worktree::manage::list(&t.worktrees).is_empty(),
        "the worktree is gone"
    );
    assert!(!t.trust.trusts(&t.worktrees), "nothing trusted");

    let _ = t.take(&run, &sup.job(false)).unwrap_err();
    assert_eq!(t.decisions().len(), 1, "asked once");

    // An agent cannot say yes; the person can.
    let answer = |kind: OriginKind| {
        let origin = Origin {
            kind,
            session_id: (kind == OriginKind::Agent)
                .then(|| "0190f3c2-0000-7000-8000-0000000000aa".into()),
            device: None,
            attendance: None,
            via: None,
            role: None,
        };
        let request = gruntas_client::host_command::DecideRequest {
            decision: asked[0].id.clone(),
            choice: Choice::Option(asked[0].options[0].id.clone()),
            origin,
            approval: None,
        };
        super::lists::answer(
            &t.dir,
            &d.join("t-sessions"),
            "user",
            "device",
            &request,
            jiff::Timestamp::now(),
        )
        .unwrap()
    };
    assert!(answer(OriginKind::Agent).is_err(), "a person's alone");
    let d1 = answer(OriginKind::Person).unwrap();
    assert_eq!(d1.state, DecisionState::Applied, "applied once answered");
    let (_, job) = t
        .take(&run, &sup.job(false))
        .expect("the person said yes to these files");
    assert!(t.trust.trusts(&trust::root(&job.applied.cwd)));
}

/// FL21: a repository the supervisor does not trust sends no print, and a
/// target with no clone of it refuses it as it always has, cloning
/// nothing. Without access to the origin, the task is refused with git's
/// own reason.
#[test]
fn fl21_untrusted_there_or_unreachable_is_refused_with_the_reason() {
    let d = scratch("refused");
    let (origin, sup) = with_origin(&d);
    let t = Target::new(&d);
    let mut untrusted = sup.job(false);
    untrusted.trust = None;
    let refused = t
        .take(
            &task(Some(format!("file://{}", origin.display())), None, ORIGIN),
            &untrusted,
        )
        .unwrap_err();
    assert!(
        matches!(&refused, HostAnswer::Refused { code, message } if code == "no_clone" && message.contains("does not trust it either")),
        "{refused:?}"
    );
    assert!(clones::list(&t.worktrees).is_empty(), "nothing cloned");

    let gone = format!("file://{}", d.join("gone.git").display());
    let refused = t
        .take(&task(Some(gone), None, ORIGIN), &sup.job(false))
        .unwrap_err();
    let HostAnswer::Refused { code, message } = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(code, "no_clone");
    assert!(
        message.contains("could not make one: git could not clone")
            && message
                .to_lowercase()
                .contains("does not appear to be a git repository"),
        "git's own words: {message}"
    );
}

/// A repository with no origin: a big file, then a hook, committed, and
/// trusted.
fn lonely(d: &Path, name: &str, big: usize) -> Supervisor {
    let repo = d.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    write(&repo, "assets/blob.bin", &noise(big, 7));
    write(&repo, ".claude/settings.json", br#"{"hooks": {}}"#);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let s = Supervisor::new(d, repo);
    s.trust.trust(&trust::root(&s.repo)).unwrap();
    s
}

/// FL22: a repository with no origin is delegated to a machine with no
/// clone of it over a direct path, and runs; a second task sends only the
/// new commits.
#[test]
fn fl22_a_repository_with_no_origin_goes_over_a_direct_path_and_then_only_what_is_new() {
    let d = scratch("direct");
    let sup = lonely(&d, "lone", 400_000);
    let t = Target::new(&d);
    let serving = history::serve(&sup.repo, &[IpAddr::V4(Ipv4Addr::LOCALHOST)]).unwrap();
    let job = sup.job(true);
    assert!(
        job.commits.is_empty(),
        "the history goes directly, not in the job"
    );
    serving.set_base(&job.base);
    let origin = "local:0190f3c2-0000-7000-8000-00000000beef";

    let (repo, applied) = t
        .take(&task(None, Some(serving.offer.clone()), origin), &job)
        .unwrap();
    assert_eq!(repo, clones::path(&t.worktrees, origin));
    assert_eq!(
        std::fs::read(applied.applied.cwd.join("assets/blob.bin")).unwrap(),
        noise(400_000, 7),
        "it runs on the whole history"
    );
    let first = serving.sent.load(std::sync::atomic::Ordering::SeqCst);
    assert!(first > 400_000, "all of it the first time: {first}");

    write(&sup.repo, "src/new.rs", b"fn new() {}\n");
    git(&sup.repo, &["add", "."]);
    git(&sup.repo, &["commit", "-q", "-m", "new"]);
    let job = sup.job(true);
    serving.set_base(&job.base);
    let (_, applied) = t
        .take(&task(None, Some(serving.offer.clone()), origin), &job)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(applied.applied.cwd.join("src/new.rs")).unwrap(),
        "fn new() {}\n"
    );
    let second = serving.sent.load(std::sync::atomic::Ordering::SeqCst) - first;
    assert!(
        second < 4_000,
        "only the new commit the second time: {second} bytes"
    );
    assert_eq!(serving.served.load(std::sync::atomic::Ordering::SeqCst), 2);

    // Without a direct path the history fits in the job, and goes there.
    assert!(!sup.job(false).commits.is_empty());
}

/// FL22: with no direct path and a history too big for a job, the task is
/// refused saying why and what to do; with one, the history is left for
/// the target to read directly.
#[test]
fn fl22_no_direct_path_and_a_big_history_is_refused_saying_why() {
    let d = scratch("big");
    let sup = lonely(&d, "huge", (handoff::MAX_JOB + (2 << 20)) as usize);
    let e = handoff::pack_job_for(&sup.repo, "job", "go", false).unwrap_err();
    assert!(e.starts_with("this repository has no origin the target can reach, and ") && e.ends_with("MB of history can't go through the relay; push it, or connect the machines directly"), "{e}");
    assert_eq!(
        history::too_big(1_200_000_000, false),
        "this repository has no origin the target can reach, and 1.2 GB of history can't go through the relay; push it, or connect the machines directly"
    );
    assert!(
        handoff::pack_job_for(&sup.repo, "job", "go", true)
            .unwrap()
            .commits
            .is_empty()
    );
}

/// A relay between the two machines: every byte the supervisor sends
/// through it kept, and the one at `flip` of each connection, if any,
/// changed on the way.
fn relay(to: &str, flip: Option<usize>) -> (String, Arc<Mutex<Vec<u8>>>) {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let at = l.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (to, kept) = (to.to_string(), seen.clone());
    std::thread::spawn(move || {
        for client in l.incoming().flatten() {
            let Ok(server) = TcpStream::connect(&to) else {
                continue;
            };
            let (mut c_in, mut s_out) = (client.try_clone().unwrap(), server.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut c_in, &mut s_out);
            });
            let (mut s_in, mut c_out, kept) = (server, client, kept.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let mut start = 0;
                loop {
                    let n = match s_in.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    kept.lock().unwrap().extend_from_slice(&buf[..n]);
                    if let Some(at) = flip.filter(|at| (start..start + n).contains(at)) {
                        buf[at - start] ^= 0x01;
                    }
                    start += n;
                    if c_out.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (at, seen)
}

/// FL22: the history is sealed end to end. A relay between the machines
/// reads none of it (neither the files nor git's pack), and a byte it
/// changes is found: the transfer fails, tried again from the start and
/// failing again, and nothing of it lands.
#[test]
fn fl22_a_hostile_relay_can_neither_read_nor_alter_the_history() {
    let d = scratch("sealed");
    let sup = lonely(&d, "lone", 100_000);
    let base = git(&sup.repo, &["rev-parse", "HEAD"]);
    let serving = history::serve(&sup.repo, &[IpAddr::V4(Ipv4Addr::LOCALHOST)]).unwrap();
    serving.set_base(&base);
    let fresh = |name: &str| {
        let r = d.join(name);
        git(&d, &["init", "-q", "--bare", name]);
        r
    };

    let (via, seen) = relay(&serving.offer.addresses[0], None);
    let offer = HistoryOffer {
        addresses: vec![via],
        key: serving.offer.key.clone(),
    };
    let reader = fresh("read.git");
    history::fetch(&offer, &reader, &base, &[]).unwrap();
    assert_eq!(
        git(
            &reader,
            &["rev-parse", &format!("{}{base}", handoff::JOB_REFS)]
        ),
        base,
        "it came whole"
    );
    let seen = seen.lock().unwrap().clone();
    assert!(seen.len() > 100_000, "the relay carried it: {}", seen.len());
    let file = noise(100_000, 7);
    assert!(
        !seen
            .windows(32)
            .any(|w| file.windows(32).take(2000).any(|f| f == w)),
        "the relay read the file"
    );
    assert!(
        !seen.windows(4).any(|w| w == b"PACK") && !seen.windows(9).any(|w| w == b"git bundl"),
        "the relay read git's bundle"
    );

    let (via, _) = relay(&serving.offer.addresses[0], Some(50_000));
    let offer = HistoryOffer {
        addresses: vec![via],
        key: serving.offer.key.clone(),
    };
    let altered = fresh("altered.git");
    let e = history::fetch(&offer, &altered, &base, &[]).unwrap_err();
    assert!(e.contains("does not open with the job's key"), "{e}");
    assert!(
        git(&altered, &["for-each-ref"]).is_empty()
            && gruntas_api::git::command(&altered)
                .unwrap()
                .args(["cat-file", "-e", &base])
                .status()
                .map(|s| !s.success())
                .unwrap(),
        "nothing of it landed"
    );

    // Without the key, the supervisor says nothing at all.
    let wrong = HistoryOffer {
        addresses: serving.offer.addresses.clone(),
        key: "00".repeat(32),
    };
    assert!(history::fetch(&wrong, &fresh("wrong.git"), &base, &[]).is_err());
}
