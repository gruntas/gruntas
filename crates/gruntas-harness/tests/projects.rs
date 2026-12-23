//! The projects train's acceptance tests (the projects spec), landed
//! pending by its contract ticket, PJ01: one module per ticket, one test
//! per acceptance criterion, each ignored naming the ticket that makes it
//! pass. A ticket un-ignores its own module's tests and writes their
//! bodies, moving one to where its seam lives when that reads better (a
//! resolver table test beside the resolver, a golden case under
//! `tests/golden`), and says so; editing another ticket's test is a
//! deviation its PR names.
//!
//! The seams are the spec's Testing decisions: the resolver as a pure
//! function over fixture repositories built in a temporary directory
//! (`gruntas_client::project`); two people with two homes each against one
//! stand-in registry (gruntas-devregistry, which stores and misbehaves on
//! the `project` and `ledger` record kinds, `tests/projects.rs` there);
//! the hostile-registry cases, as CS10's; golden CLI output
//! (`tests/golden/cases`); and the MCP tools, tested as the god tools are.
//! The contract is `gruntas_client::store::project`,
//! `gruntas_client::store::ledger` and `gruntas_client::project`, whose
//! shared vectors are `crates/gruntas-core/tests/fixtures/project_vectors.json`.

/// PJ02 — Resolve every directory to one project, everywhere.
#[cfg(unix)]
mod pj02 {
    use gruntas_client::project::{self, Resolution, Resolver, Unresolved};
    use gruntas_harness::protocol::{Activity, PluginHarness, Registration};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// A scratch directory with a home of its own (its `.gitconfig` and
    /// `.ssh/config`), where fixture repositories are built.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            // Short and under /tmp: a daemon's socket path fits `sun_path`.
            let root =
                PathBuf::from("/tmp").join(format!("gruntas-pj02-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("home/.ssh")).unwrap();
            Scratch(root.canonicalize().unwrap())
        }

        fn home(&self) -> PathBuf {
            self.0.join("home")
        }

        /// git in `dir` as this scratch's home sees it.
        fn git(&self, dir: &Path, args: &[&str]) {
            std::fs::create_dir_all(dir).unwrap();
            let out = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.com",
                    "-c",
                    "init.defaultBranch=main",
                    "-c",
                    "protocol.file.allow=always",
                ])
                .args(args)
                .current_dir(dir)
                .env("HOME", self.home())
                .env("XDG_CONFIG_HOME", self.home().join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} in {}: {}",
                dir.display(),
                String::from_utf8_lossy(&out.stderr)
            );
        }

        /// A repository at `name` with one commit and these remotes.
        fn repo(&self, name: &str, remotes: &[(&str, &str)]) -> PathBuf {
            let dir = self.0.join(name);
            self.git(&dir, &["init", "-q"]);
            self.git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
            for (n, url) in remotes {
                self.git(&dir, &["remote", "add", n, url]);
            }
            dir
        }

        fn resolver(&self) -> Resolver {
            Resolver {
                home: Some(self.home()),
                ..Resolver::default()
            }
        }

        fn resolve(&self, dir: &Path) -> Resolution {
            self.resolver().resolve(dir).0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The person's multi-account setup: `github-work` an ssh Host alias
    /// for github.com (a Match block before it, which the resolver
    /// ignores, and an Include), and `gh:` an insteadOf shorthand defined
    /// in a file only an includeIf takes in.
    fn person(s: &Scratch) {
        std::fs::create_dir_all(s.home().join(".ssh/conf.d")).unwrap();
        std::fs::write(s.home().join(".ssh/config"), "Include conf.d/*\n\nMatch host github-work\n  HostName wrong.example\n\nHost github-work\n  HostName github.com\n  User git\n").unwrap();
        std::fs::write(
            s.home().join(".ssh/conf.d/lab"),
            "Host nope lab* !labs\n  HostName gitlab.com\n",
        )
        .unwrap();
        std::fs::write(s.home().join("work.gitconfig"), "[url \"git@github.com:\"]\n\tinsteadOf = gh:\n[url \"https://wrong.example/\"]\n\tinsteadOf = gh\n").unwrap();
        std::fs::write(
            s.home().join(".gitconfig"),
            format!(
                "[includeIf \"gitdir:{}/\"]\n\tpath = {}\n",
                s.0.display(),
                s.home().join("work.gitconfig").display()
            ),
        )
        .unwrap();
    }

    fn origin(r: &Resolution) -> &str {
        match r {
            Resolution::Project(p) => &p.origin,
            other => panic!("not a project: {other:?}"),
        }
    }

    fn local_id(r: &Resolution) -> String {
        match r {
            Resolution::Local(l) => l.id.clone(),
            other => panic!("not a local project: {other:?}"),
        }
    }

    #[test]
    fn pj02_table_tests_over_fixture_repos_linked_worktrees_submodule_bare_with_worktrees_orphaned_several_remotes_no_remote_file_origin_includeif_insteadof_ssh_host_aliases()
     {
        let s = Scratch::new("table");
        person(&s);
        // Linked worktrees: one project, one common directory.
        let main = s.repo("main", &[("origin", "git@github-work:trip1/gruntas")]);
        s.git(&main, &["worktree", "add", "-q", "../main-wt"]);
        std::fs::create_dir_all(main.join("deep/er")).unwrap();
        // A submodule: its own project.
        let lib = s.repo("lib", &[]);
        s.git(
            &main,
            &[
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "vendor/lib",
            ],
        );
        s.git(
            &main.join("vendor/lib"),
            &[
                "remote",
                "set-url",
                "origin",
                "https://gitlab.com/Acme/Lib.git",
            ],
        );
        // A bare repository with a worktree.
        s.git(
            &s.0,
            &["clone", "-q", "--bare", main.to_str().unwrap(), "bare.git"],
        );
        let bare = s.0.join("bare.git");
        s.git(
            &bare,
            &[
                "remote",
                "set-url",
                "origin",
                "ssh://git@altssh.bitbucket.org:443/Acme/Bare.git",
            ],
        );
        s.git(&bare, &["worktree", "add", "-q", "../bare-wt"]);
        // An orphaned worktree: its main checkout gone.
        let gone = s.repo("gone", &[("origin", "https://github.com/trip1/gone")]);
        s.git(&gone, &["worktree", "add", "-q", "../gone-wt"]);
        std::fs::remove_dir_all(&gone).unwrap();
        // Several remotes, none origin; a sole remote that is not origin.
        let several = s.repo(
            "several",
            &[
                ("upstream", "https://github.com/trip1/up"),
                ("fork", "https://github.com/me/up"),
            ],
        );
        let sole = s.repo("sole", &[("upstream", "https://github.com/trip1/sole")]);
        // No remote; a file:// origin; a plain-path origin.
        let none = s.repo("none", &[]);
        let file = s.repo("file", &[("origin", "file:///srv/git/app.git")]);
        let path = s.repo("path", &[("origin", "/srv/git/app.git")]);
        // insteadOf from the includeIf file; an Included ssh Host pattern.
        let short = s.repo("short", &[("origin", "gh:Trip1/Gruntas")]);
        let lab = s.repo("lab", &[("origin", "git@lab:Acme/Lab.git")]);
        let outside = s.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();

        let gruntas = "github.com/trip1/gruntas";
        for (dir, want) in [
            (&main, gruntas),
            (&main.join("deep/er"), gruntas),
            (&s.0.join("main-wt"), gruntas),
            (&main.join("vendor/lib"), "gitlab.com/acme/lib"),
            (&bare, "bitbucket.org/acme/bare"),
            (&s.0.join("bare-wt"), "bitbucket.org/acme/bare"),
            (&sole, "github.com/trip1/sole"),
            (&short, gruntas),
            (&lab, "gitlab.com/acme/lab"),
        ] {
            assert_eq!(origin(&s.resolve(dir)), want, "{}", dir.display());
        }
        let Resolution::Project(p) = s.resolve(&s.0.join("main-wt")) else {
            unreachable!()
        };
        assert_eq!(
            p.common_dir,
            main.join(".git").canonicalize().unwrap(),
            "a linked worktree shares its main checkout's common directory"
        );
        assert_eq!(
            (p.alias.as_str(), p.remote.as_str(), p.id_origin.as_str()),
            ("gruntas", "origin", gruntas)
        );
        let Resolution::Project(sub) = s.resolve(&main.join("vendor/lib")) else {
            unreachable!()
        };
        assert_ne!(
            sub.common_dir, p.common_dir,
            "a submodule is its own repository"
        );

        match s.resolve(&s.0.join("gone-wt")) {
            Resolution::Unresolved(u @ Unresolved::OrphanedWorktree { .. }) => {
                assert!(u.line().contains("git worktree repair"), "{}", u.line())
            }
            other => panic!(
                "an orphaned worktree is an error naming the repair, never a fallback: {other:?}"
            ),
        }
        match s.resolve(&several) {
            Resolution::Unresolved(Unresolved::SeveralRemotes { remotes }) => {
                assert_eq!(remotes, ["upstream", "fork"])
            }
            other => panic!("{other:?}"),
        }
        // The sole remote chosen is remembered: adding origin later never
        // flips it.
        s.git(
            &sole,
            &["remote", "add", "origin", "https://github.com/someone/else"],
        );
        assert_eq!(origin(&s.resolve(&sole)), "github.com/trip1/sole");

        // A sole remote that is a local path keeps the repository local only
        // until it has a remote that names a project.
        let backup = s.repo("backup", &[("backup", "/srv/git/backup.git")]);
        local_id(&s.resolve(&backup));
        s.git(
            &backup,
            &["remote", "add", "origin", "https://github.com/trip1/backup"],
        );
        assert_eq!(origin(&s.resolve(&backup)), "github.com/trip1/backup");
        // The cache, from a subdirectory: an edit to an included file (named
        // relative to the work tree) is seen.
        std::fs::write(main.join(".git/remotes.inc"), "").unwrap();
        s.git(&main, &["config", "include.path", "remotes.inc"]);
        let deep = main.join("deep/er");
        assert_eq!(origin(&s.resolver().cached(&deep)), gruntas);
        std::fs::write(main.join(".git/remotes.inc"), "[url \"https://github.com/trip1/moved\"]\n\tinsteadOf = git@github-work:trip1/gruntas\n").unwrap();
        assert_eq!(
            origin(&s.resolver().cached(&deep)),
            "github.com/trip1/moved",
            "the include's edit is seen"
        );
        std::fs::write(main.join(".git/remotes.inc"), "").unwrap();
        assert_eq!(origin(&s.resolver().cached(&deep)), gruntas);
        let (n, f, pth) = (
            local_id(&s.resolve(&none)),
            local_id(&s.resolve(&file)),
            local_id(&s.resolve(&path)),
        );
        assert!(
            n != f && f != pth && n.len() == 16,
            "each local project has an id of its own: {n} {f} {pth}"
        );
        assert_eq!(local_id(&s.resolve(&none)), n, "written once, read back");
        assert_eq!(s.resolve(&outside), Resolution::NotARepo);

        // The files-only reading (a hook's fallback) agrees wherever the
        // answer lives in the repository's own config.
        let files = Resolver {
            home: Some(s.home()),
            files_only: true,
            ..Resolver::default()
        };
        for dir in [
            &main,
            &s.0.join("main-wt"),
            &main.join("vendor/lib"),
            &bare,
            &s.0.join("bare-wt"),
            &sole,
            &none,
            &several,
            &s.0.join("gone-wt"),
            &outside,
        ] {
            assert_eq!(
                files.resolve(dir).0,
                s.resolve(dir),
                "files only: {}",
                dir.display()
            );
        }
    }

    #[test]
    fn pj02_github_work_alias_mixed_case_https_ssh_github_com_443_and_an_insteadof_shorthand_all_resolve_to_github_com_trip1_gruntas()
     {
        let s = Scratch::new("canon");
        person(&s);
        for (i, url) in [
            "git@github-work:trip1/gruntas",
            "https://github.com/Trip1/Gruntas.git",
            "ssh://git@ssh.github.com:443/trip1/gruntas",
            "gh:trip1/gruntas",
        ]
        .into_iter()
        .enumerate()
        {
            let dir = s.repo(&format!("r{i}"), &[("origin", url)]);
            assert_eq!(
                origin(&s.resolve(&dir)),
                "github.com/trip1/gruntas",
                "{url}"
            );
        }
        // Path case is kept where the host doesn't fold it.
        let other = s.repo(
            "other",
            &[("origin", "https://git.example.com/Trip1/Gruntas.git")],
        );
        assert_eq!(origin(&s.resolve(&other)), "git.example.com/Trip1/Gruntas");
    }

    /// A daemon in this process, on a scratch home and runtime directory.
    struct Daemon<'a> {
        s: &'a Scratch,
    }

    impl<'a> Daemon<'a> {
        fn up(s: &'a Scratch) -> Daemon<'a> {
            use gruntas_harness::daemon::server;
            std::fs::create_dir_all(s.0.join("run")).unwrap();
            let d = Daemon { s };
            let socket = d.socket();
            std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
            let daemon = std::thread::spawn(move || {
                let factory: server::Factory = Box::new(|_, _| {
                    Err(gruntas_harness::engine::EngineError::new(
                        "no_sessions",
                        "this test runs none",
                    ))
                });
                server::run(
                    server::Options {
                        socket,
                        idle: None,
                        gruntas_version: "test".into(),
                        ..Default::default()
                    },
                    factory,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while std::os::unix::net::UnixStream::connect(d.socket()).is_err() {
                assert!(!daemon.is_finished(), "the daemon did not start");
                assert!(Instant::now() < deadline, "the daemon never listened");
                std::thread::sleep(Duration::from_millis(5));
            }
            d
        }

        fn env(&self) -> impl Fn(&str) -> String + '_ {
            move |k| match k {
                "HOME" => self.s.home().display().to_string(),
                "XDG_RUNTIME_DIR" => self.s.0.join("run").display().to_string(),
                _ => String::new(),
            }
        }

        fn socket(&self) -> PathBuf {
            gruntas_harness::daemon::socket(&self.env()).unwrap()
        }

        fn dir(&self) -> PathBuf {
            gruntas_harness::daemon::dir(&self.env()).unwrap()
        }

        /// `session` registered in `cwd` as its SessionStart hook does: the
        /// directory, no origin read.
        fn register(&self, session: &str, cwd: &Path) {
            let r = Registration {
                session_id: session.into(),
                harness: PluginHarness::Claude,
                harness_pid: Some(std::process::id()),
                config_home: None,
                cwd: Some(cwd.display().to_string()),
                repository: None,
                transcript_path: None,
                attendance: None,
            };
            gruntas_harness::hook::send(
                &self.socket(),
                &cwd.display().to_string(),
                "test",
                Activity::Register(r),
            )
            .unwrap();
        }

        /// A list written by `session`'s agent: the project it was filed
        /// under, or the refusal's words.
        fn list(&self, session: &str, key: &str) -> Result<String, String> {
            let a = Activity::List {
                session_id: session.into(),
                key: key.into(),
                title: "Work".into(),
                reference: None,
                tasks: Vec::new(),
                state: None,
                pr: None,
            };
            gruntas_harness::hook::ask(&self.socket(), "/", "test", a)
                .map(|a| a.list.expect("a list").project)
                .map_err(|(_, why)| why)
        }

        /// The project the daemon's status files `session` under, once it
        /// is `want`.
        fn status_project(&self, session: &str, want: Option<&str>) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let tasks = gruntas_harness::daemon::tasks::Tasks::read(&self.dir());
                let got = tasks
                    .get(session)
                    .and_then(|t| t.metadata.gruntas.project.as_ref().map(|p| p.value.clone()));
                if got.as_deref() == want {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "status files {session} under {got:?}, not {want:?}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    #[test]
    fn pj02_several_remotes_none_origin_the_session_runs_status_shows_unresolved_and_a_list_write_is_refused_with_the_pick_a_remote_line()
     {
        let s = Scratch::new("unres");
        let repo = s.repo(
            "repo",
            &[
                ("upstream", "https://github.com/trip1/app"),
                ("fork", "https://github.com/me/app"),
            ],
        );
        let d = Daemon::up(&s);
        d.register("s1", &repo);
        // It runs: registered, its status kept, under `unresolved`.
        d.status_project("s1", Some(project::UNRESOLVED));
        let why = d.list("s1", "work").unwrap_err();
        assert!(
            why.contains("Pick one with gruntas project remote <name>"),
            "{why}"
        );
        // The session start shows the fix (the hook's warning).
        let warning = gruntas_harness::hook::unresolved_warning(
            PluginHarness::Claude,
            Some(repo.to_str().unwrap()),
        )
        .unwrap();
        assert!(
            warning.contains("gruntas project remote <name>"),
            "{warning}"
        );
        // Picking a remote resolves it, the session's status included.
        project::choose_remote(&repo, "upstream").unwrap();
        assert_eq!(d.list("s1", "work").unwrap(), "github.com/trip1/app");
        gruntas_harness::hook::send(
            &d.socket(),
            "/",
            "test",
            Activity::Active {
                session_id: "s1".into(),
            },
        )
        .unwrap();
        d.status_project("s1", Some("github.com/trip1/app"));
        assert!(
            project::choose_remote(&repo, "nope")
                .unwrap_err()
                .contains("Its remotes: upstream, fork")
        );
        s.git(&repo, &["remote", "add", "mirror", "/srv/git/app.git"]);
        assert!(
            project::choose_remote(&repo, "mirror")
                .unwrap_err()
                .contains("names no project"),
            "a path remote is refused"
        );
        assert_eq!(
            project::resolve(&repo).key().as_deref(),
            Some("github.com/trip1/app"),
            "and the choice stands"
        );
    }

    #[test]
    fn pj02_a_repo_with_no_remote_gets_local_id_moving_the_folder_keeps_it_and_its_list_works_and_never_syncs()
     {
        let s = Scratch::new("local");
        let repo = s.repo("scratch", &[]);
        let Resolution::Local(l) = project::resolve(&repo) else {
            panic!("a repo with no remote is a local project")
        };
        let key = format!("local:{}", l.id);
        assert_eq!(project::resolve(&repo).key().as_deref(), Some(key.as_str()));
        // Moved: the same id, read from its common git directory.
        let moved = s.0.join("elsewhere");
        std::fs::rename(&repo, &moved).unwrap();
        assert_eq!(
            project::resolve(&moved).key().as_deref(),
            Some(key.as_str())
        );
        let d = Daemon::up(&s);
        d.register("s1", &moved);
        d.status_project("s1", Some(&key));
        assert_eq!(
            d.list("s1", "scratch-work").unwrap(),
            key,
            "a local project's list works"
        );
        let store =
            gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(store.list(&key, "scratch-work").is_some());
        // Never syncs: nothing waits to be sent to the store.
        let outbox = std::fs::read_to_string(d.dir().join("list-outbox.json")).unwrap_or_default();
        assert!(
            !outbox.contains(&key),
            "a local project's list never leaves this machine: {outbox}"
        );
        // Gaining an origin adopts it, with its unfinished list.
        s.git(
            &moved,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/trip1/scratch",
            ],
        );
        assert_eq!(d.list("s1", "other").unwrap(), "github.com/trip1/scratch");
        let store =
            gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(
            store
                .list("github.com/trip1/scratch", "scratch-work")
                .is_some()
                && store.list(&key, "scratch-work").is_none(),
            "adopted with its unfinished list"
        );
    }

    #[test]
    fn pj02_local_and_no_project_appear_nowhere_and_outside_git_status_shows_not_a_repo() {
        let s = Scratch::new("none");
        let outside = s.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let d = Daemon::up(&s);
        d.register("s1", &outside);
        d.status_project("s1", None);
        assert_eq!(project::resolve(&outside).label(), "not a repo");
        // `gruntas status` heads a session with no project `not a repo`
        // (its golden heading: cli::agents' pj02 unit test).
        // A held prompt outside git is filed under `not a repo`, never `local`.
        let sessions = s.0.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            s.0.join(gruntas_api::home::CONFIG),
            r#"{"permissionPrompts":"allow"}"#,
        )
        .unwrap();
        let input = serde_json::json!({"command": "rm -rf build"});
        let held = gruntas_harness::daemon::held::open(
            &d.dir(),
            &sessions,
            "s1",
            "Bash",
            &input,
            None,
            gruntas_client::project::resolve(&outside).key().as_deref(),
            jiff::Timestamp::now(),
        )
        .unwrap();
        assert!(held.is_some(), "the prompt is held");
        let store =
            gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(
            store
                .lists()
                .iter()
                .all(|l| l.project != "local" && l.project != "(no project)"),
            "{:?}",
            store.lists()
        );
        assert!(
            store
                .lists()
                .iter()
                .any(|l| l.project == project::NOT_A_REPO)
        );
        let out = d.list("s1", "k").unwrap_err();
        assert!(out.contains("Not in a git repository"), "{out}");
    }

    #[test]
    fn pj02_the_daemon_sees_a_remote_changed_mid_session_without_a_restart() {
        let s = Scratch::new("moved");
        let repo = s.repo("repo", &[("origin", "https://github.com/trip1/old")]);
        let d = Daemon::up(&s);
        d.register("s1", &repo);
        d.status_project("s1", Some("github.com/trip1/old"));
        assert_eq!(d.list("s1", "a").unwrap(), "github.com/trip1/old");
        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/trip1/new",
            ],
        );
        assert_eq!(
            d.list("s1", "b").unwrap(),
            "github.com/trip1/new",
            "a list write resolves again"
        );
        // Activity asks for the next sweep's read: the status follows.
        gruntas_harness::hook::send(
            &d.socket(),
            "/",
            "test",
            Activity::Active {
                session_id: "s1".into(),
            },
        )
        .unwrap();
        d.status_project("s1", Some("github.com/trip1/new"));
    }
}

/// PJ03 — Name, alias and rename projects.
#[cfg(unix)]
mod pj03 {
    use gruntas_api::Client;
    use gruntas_api::state::Kind as WireKind;
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind as DeviceKind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::host_command::ListsQuery;
    use gruntas_client::project::catalog::{self, Catalog, Known};
    use gruntas_client::project::{Resolution, Resolver};
    use gruntas_client::protocol::Activity;
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::daemon::lists::{Asker, Caller, take};
    use gruntas_harness::sync::projects;
    use gruntas_harness::sync::shared_lists::{self, Keys, Shared};
    use std::collections::HashSet;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;

    const T0: u64 = 1_790_000_000;
    pub(super) const SESSION: &str = "0190f3c2-0000-7000-8000-0000000000a1";

    /// A scratch directory: a home of its own (its `.ssh/config`), the
    /// fixture repositories, and each machine's daemon directory.
    pub(super) struct Scratch(pub(super) PathBuf);

    impl Scratch {
        pub(super) fn new(name: &str) -> Scratch {
            let root =
                std::env::temp_dir().join(format!("gruntas-pj03-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("home/.ssh")).unwrap();
            std::fs::write(
                root.join("home/.ssh/config"),
                "Host github-work\n  HostName github.com\n",
            )
            .unwrap();
            Scratch(root.canonicalize().unwrap())
        }

        pub(super) fn home(&self) -> PathBuf {
            self.0.join("home")
        }

        pub(super) fn resolver(&self) -> Resolver {
            Resolver {
                home: Some(self.home()),
                ..Resolver::default()
            }
        }

        pub(super) fn git(&self, dir: &Path, args: &[&str]) {
            std::fs::create_dir_all(dir).unwrap();
            let out = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.com",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(args)
                .current_dir(dir)
                .env("HOME", self.home())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        /// A repository at `at` whose origin is `url`.
        pub(super) fn repo(&self, at: &str, url: &str) -> PathBuf {
            let dir = self.0.join(at);
            self.git(&dir, &["init", "-q"]);
            self.git(&dir, &["remote", "add", "origin", url]);
            dir
        }

        /// A machine's daemon directory.
        pub(super) fn daemon(&self, name: &str) -> PathBuf {
            let d = self.0.join("daemon").join(name);
            std::fs::create_dir_all(&d).unwrap();
            d
        }

        pub(super) fn resolve(&self, dir: &Path) -> Resolution {
            self.resolver().resolve(dir).0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One of the person's machines on the stand-in.
    pub(super) struct Machine {
        device: DeviceKey,
        signing: [u8; 32],
        key: String,
    }

    impl Machine {
        fn new(name: &str) -> Machine {
            Machine {
                device: DeviceKey::generate(),
                signing: *SigningKey::generate().secret_bytes(),
                key: format!("krowk_sk_pj03#{name}"),
            }
        }
        fn signing(&self) -> SigningKey {
            SigningKey::from_secret(&self.signing).unwrap()
        }
        fn subject(&self, name: &str) -> Subject {
            Subject {
                kind: DeviceKind::Device,
                name: name.into(),
                os: "linux".into(),
                device: self.device.public(),
                signing: self.signing().public(),
            }
        }
        fn client(&self, url: &str) -> Client {
            Client::new(url, &self.key)
                .signed_by(DeviceSigner::new(self.device.id(), self.signing()).shared())
        }
    }

    /// The person: the desk and the laptop, both on their device list, and
    /// the stand-in keeping every write to misbehave with.
    pub(super) struct Person {
        _registry: gruntas_devregistry::Running,
        url: String,
        pub(super) desk: Machine,
        pub(super) laptop: Machine,
        chain: Chain,
        user: UserKey,
    }

    pub(super) fn person() -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let (desk, laptop) = (Machine::new("desk"), Machine::new("laptop"));
        let (chain, start) = Chain::start(desk.subject("desk"), &desk.signing(), None, T0).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
            b.iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect()
        };
        let init = ListPost {
            entries: entries(&start.entries),
            links: Vec::new(),
            wraps: vec![(
                desk.device.id().to_string(),
                hex(&start.newest.wrap_to(&desk.device.public()).unwrap()),
            )],
            start_over: false,
        };
        desk.client(&url).init_device_list(&init).unwrap();
        let (chain, added) = chain
            .batch(
                &start.newest,
                vec![Change::Add(laptop.subject("laptop"))],
                desk.device.id(),
                &desk.signing(),
                T0 + 1,
            )
            .unwrap();
        let wraps = vec![(
            laptop.device.id().to_string(),
            hex(&added.newest.wrap_to(&laptop.device.public()).unwrap()),
        )];
        desk.client(&url)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps,
                start_over: false,
            })
            .unwrap();
        laptop.client(&url).claim_key_device().unwrap();
        let p = Person {
            _registry: registry,
            url,
            desk,
            laptop,
            chain,
            user: added.newest,
        };
        p.hostile("record");
        p
    }

    impl Person {
        pub(super) fn shared(&self, m: &Machine) -> Shared {
            Shared::connect(Keys {
                api: Arc::new(m.client(&self.url)),
                device: m.device.id(),
                signing: m.signing(),
                keys: UserKeys::new(self.user.clone(), []).unwrap(),
                chain: self.chain.clone(),
            })
            .unwrap()
        }

        /// The stand-in told to misbehave (`POST /_state_store/hostile`).
        fn hostile(&self, act: &str) {
            let addr = self
                .url
                .trim_start_matches("http://")
                .trim_end_matches("/v1");
            let mut conn = std::net::TcpStream::connect(addr).unwrap();
            write!(conn, "POST /_state_store/hostile?act={act} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let mut answer = String::new();
            conn.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        }
    }

    /// A list `key` written by the session on the machine whose daemon
    /// directory is `dir`, its repository's project `project`: the project
    /// it was filed under.
    pub(super) fn list(dir: &Path, shared: Option<&Shared>, project: &str, key: &str) -> String {
        let a = Activity::List {
            session_id: SESSION.into(),
            key: key.into(),
            title: "Work".into(),
            reference: None,
            tasks: Vec::new(),
            state: None,
            pr: None,
        };
        let who = Asker {
            caller: Caller {
                session: SESSION.into(),
                ..Caller::default()
            },
            project: project.into(),
            adopts: None,
            here: HashSet::from([SESSION.to_string()]),
            hosted: HashSet::from([SESSION.to_string()]),
        };
        take(dir, &a, &who, shared, jiff::Timestamp::now())
            .unwrap()
            .0
            .project
    }

    fn key(r: &Resolution) -> String {
        r.key().unwrap()
    }

    /// Every D10 step, each answer or error line as it is shown (the
    /// golden lines): the resolver for `.`, an alias, an origin (current,
    /// former, an old spelling, a URL through the ssh config), `local:`,
    /// trailing path segments, and both error lines.
    #[test]
    fn pj03_every_d10_step_has_a_golden_test_including_both_error_lines() {
        let s = Scratch::new("d10");
        let dir = s.daemon("desk");
        let recorded = |alias: &str, origins: &[&str]| Known {
            id: None,
            id_origin: origins[0].into(),
            origin: origins[0].into(),
            origins: origins.iter().map(|o| o.to_string()).collect(),
            alias: alias.into(),
            name: alias.into(),
            recorded: true,
        };
        let records = vec![
            recorded(
                "gruntas",
                &["github.com/trip1/gruntas", "github-work/trip1/gruntas"],
            ),
            Known {
                origin: "github.com/trip1/web".into(),
                origins: vec![
                    "github.com/trip1/web".into(),
                    "github.com/trip1/website".into(),
                ],
                ..recorded("web", &["github.com/trip1/website"])
            },
            recorded("acme-api", &["github.com/acme/api"]),
            recorded("payments-api", &["gitlab.com/acme/payments/api"]),
            recorded("scratch", &["local:0123abcd"]),
        ];
        let c = Catalog::new(records, ["github.com/trip1/gruntas-cloud".to_string()]);
        let named = |arg: &str| -> String {
            match c.name(arg, s.resolver().canonical_name(arg).as_deref()) {
                Ok(k) => k.shown(),
                Err(line) => line,
            }
        };
        // (1) `.` or a path: the resolver's answer for the directory.
        let repo = s.repo("cloud", "git@github-work:Trip1/gruntas-cloud.git");
        assert!(
            catalog::is_path(".")
                && catalog::is_path("./x")
                && catalog::is_path("/x")
                && catalog::is_path("~/x")
                && !catalog::is_path("gruntas")
        );
        let here = projects::reconcile(&dir, None, s.resolve(&repo));
        assert_eq!(
            c.of(&key(&here)).unwrap().shown(),
            "gruntas-cloud (github.com/trip1/gruntas-cloud)"
        );
        for (arg, line) in [
            // (2) an alias, case-insensitively.
            ("Gruntas", "gruntas (github.com/trip1/gruntas)"),
            // (3) an origin: current, as any URL of it; former; an old
            // spelling; through the ssh config's host alias.
            (
                "https://github.com/Trip1/Gruntas.git",
                "gruntas (github.com/trip1/gruntas)",
            ),
            ("github.com/trip1/website", "web (github.com/trip1/web)"),
            (
                "github-work/trip1/gruntas",
                "gruntas (github.com/trip1/gruntas)",
            ),
            (
                "git@github-work:trip1/web.git",
                "web (github.com/trip1/web)",
            ),
            // (4) local:<alias>.
            ("local:scratch", "scratch (local · this machine only)"),
            // (5) whole trailing path segments; several are an error.
            (
                "trip1/gruntas-cloud",
                "gruntas-cloud (github.com/trip1/gruntas-cloud)",
            ),
            ("TRIP1/WEBSITE", "web (github.com/trip1/web)"),
            (
                "api",
                "\"api\" matches two projects: acme-api (github.com/acme/api), payments-api (gitlab.com/acme/payments/api). Name one",
            ),
            // (6) otherwise an error naming close matches, never a pick by
            // prefix or substring.
            (
                "grunt",
                "No project \"grunt\". Did you mean: gruntas (github.com/trip1/gruntas), gruntas-cloud (github.com/trip1/gruntas-cloud)? All: gruntas projects",
            ),
            (
                "trip1/grunt",
                "No project \"trip1/grunt\". Did you mean: gruntas (github.com/trip1/gruntas), gruntas-cloud (github.com/trip1/gruntas-cloud)? All: gruntas projects",
            ),
            ("zzz", "No project \"zzz\". All: gruntas projects"),
        ] {
            assert_eq!(named(arg), line, "{arg}");
        }
        // A typed origin: a typo close to a project stays the error; one
        // close to none is taken as given (another machine may hold it).
        let typo = named("github.com/trip1/grunt");
        assert!(
            typo.starts_with("No project") && typo.contains("Did you mean: gruntas"),
            "{typo}"
        );
        assert_eq!(
            projects::typed_origin(
                "github.com/trip1/grunt",
                Some("github.com/trip1/grunt"),
                &typo
            ),
            None
        );
        let line = named("github.com/other/thing");
        assert_eq!(
            projects::typed_origin(
                "github.com/other/thing",
                Some("github.com/other/thing"),
                &line
            )
            .as_deref(),
            Some("github.com/other/thing")
        );
        assert_eq!(
            projects::typed_origin(
                "thing",
                Some("thing"),
                "No project \"thing\". All: gruntas projects"
            ),
            None,
            "no host, no origin"
        );
        // Not a repo, or unresolved: the refusal with its fix.
        let outside = s.0.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        assert_eq!(
            s.resolve(&outside).refusal().as_deref(),
            Some("Not in a git repository: run this in one, or name a project")
        );
    }

    /// D11: the second repository named `app` takes `<parent>-app`, kept in
    /// its record so the first holder is never renamed; an explicit alias
    /// another holds is refused naming the holder.
    #[test]
    fn pj03_two_repos_named_app_get_app_and_parent_app_and_an_explicit_colliding_alias_is_refused_naming_the_holder()
     {
        let s = Scratch::new("app");
        let dir = s.daemon("desk");
        let first = s.repo("acme/app", "https://github.com/acme/app");
        let second = s.repo("trip1/app", "git@github.com:trip1/app.git");
        let a = projects::reconcile(&dir, None, s.resolve(&first));
        assert_eq!(list(&dir, None, &key(&a), "work"), "github.com/acme/app");
        let Resolution::Project(b) = projects::reconcile(&dir, None, s.resolve(&second)) else {
            panic!("a project")
        };
        let Resolution::Project(a) = projects::reconcile(&dir, None, s.resolve(&first)) else {
            panic!("a project")
        };
        assert_eq!((a.alias.as_str(), b.alias.as_str()), ("app", "trip1-app"));
        let kept = projects::kept(&dir);
        assert!(
            kept.iter().any(|k| k.record.alias == "trip1-app")
                && kept.iter().all(|k| k.record.alias != "app"),
            "the fallback is recorded, the first holder needs none: {kept:?}"
        );
        let catalog = projects::catalog(&dir, None, &s.resolver(), Vec::new());
        let second_one = catalog.of(&b.origin).unwrap().clone();
        let refused = projects::set_alias(
            &dir,
            None,
            &second_one,
            &catalog,
            &catalog::alias_typed("App").unwrap(),
        )
        .unwrap_err();
        assert_eq!(
            refused,
            "The alias app is taken by app (github.com/acme/app). Pick another: gruntas project alias <name>"
        );
        // A free one is taken, and kept.
        projects::set_alias(&dir, None, &second_one, &catalog, "app2").unwrap();
        assert_eq!(
            projects::catalog(&dir, None, &s.resolver(), Vec::new())
                .name("app2", None)
                .unwrap()
                .origin,
            "github.com/trip1/app"
        );
        assert!(catalog::alias_typed("local").is_err() && catalog::alias_typed("a b").is_err());
    }

    /// D7, D8: a personal repository's origin changes: its record joins the
    /// new origin (the old one former), its lists stay where they are filed
    /// and its rules with them, the next CLI output says so once; a second
    /// machine on the old URL still resolves to the same project, and its
    /// doctor prints the set-url line.
    #[test]
    fn pj03_a_personal_rename_keeps_lists_and_rules_shows_the_notice_once_and_a_second_machine_on_the_old_url_resolves_with_doctor_printing_set_url()
     {
        let s = Scratch::new("rename");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let repo = s.repo("gruntas", "https://github.com/trip1/gruntas");
        let before = projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo));
        assert_eq!(
            list(&desk_dir, Some(&desk), &key(&before), "work"),
            "github.com/trip1/gruntas"
        );
        assert!(
            projects::kept(&desk_dir).is_empty(),
            "nothing to record yet: no record written"
        );
        let id = desk
            .list("github.com/trip1/gruntas", "work")
            .unwrap()
            .unwrap()
            .id;

        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/gruntas/gruntas",
            ],
        );
        let Resolution::Project(after) =
            projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo))
        else {
            panic!("a project")
        };
        assert_eq!(
            (
                after.origin.as_str(),
                after.id_origin.as_str(),
                after.alias.as_str()
            ),
            (
                "github.com/gruntas/gruntas",
                "github.com/trip1/gruntas",
                "gruntas"
            )
        );
        assert_eq!(
            projects::take_notices(&desk_dir),
            [
                "gruntas now follows github.com/gruntas/gruntas (was github.com/trip1/gruntas). Lists and rules stay with it."
            ]
        );
        assert!(projects::take_notices(&desk_dir).is_empty(), "said once");
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo));
        assert!(
            projects::take_notices(&desk_dir).is_empty(),
            "and never again"
        );

        // Its list stays filed where it was, with its id; a new one goes under
        // the new origin; the rules learned under the old origin are its.
        assert_eq!(
            list(&desk_dir, Some(&desk), &after.origin, "work"),
            "github.com/trip1/gruntas"
        );
        assert_eq!(
            desk.list("github.com/trip1/gruntas", "work")
                .unwrap()
                .unwrap()
                .id,
            id
        );
        assert_eq!(
            list(&desk_dir, Some(&desk), &after.origin, "next"),
            "github.com/gruntas/gruntas"
        );
        assert!(projects::same_project(
            &desk_dir,
            "github.com/trip1/gruntas",
            "github.com/gruntas/gruntas"
        ));
        let q = |k: &Known| ListsQuery {
            project: Some(k.origin.clone()),
            also: k.also(),
            ..ListsQuery::default()
        };
        let shown = |sh: &Shared, k: &Known| {
            shared_lists::page(sh, &q(k), jiff::Timestamp::now(), None)
                .unwrap()
                .unwrap()
                .lists
                .into_iter()
                .map(|l| l.key)
                .collect::<Vec<_>>()
        };

        // The laptop, still on the old URL: the same project, both lists.
        let old = s.repo("laptop/gruntas", "git@github.com:trip1/gruntas.git");
        let Resolution::Project(there) =
            projects::reconcile(&laptop_dir, Some(&laptop), s.resolve(&old))
        else {
            panic!("a project")
        };
        assert_eq!(
            (
                there.origin.as_str(),
                there.id_origin.as_str(),
                there.alias.as_str()
            ),
            (
                "github.com/trip1/gruntas",
                "github.com/trip1/gruntas",
                "gruntas"
            )
        );
        let catalog = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        let k = catalog.name("gruntas", None).unwrap().clone();
        assert_eq!(
            (k.origin.as_str(), k.id.clone()),
            (
                "github.com/gruntas/gruntas",
                Some(hex(&laptop
                    .ids()
                    .canonical_project("github.com/trip1/gruntas")
                    .0))
            )
        );
        assert_eq!(catalog.of("github.com/trip1/gruntas"), Some(&k));
        let mut keys = shown(&laptop, &k);
        keys.sort();
        assert_eq!(keys, ["next", "work"]);
        assert!(
            projects::take_notices(&laptop_dir).is_empty(),
            "a machine that renamed nothing says nothing"
        );
        let (said, fix) =
            projects::moved(&laptop_dir, Some(&laptop), &old).expect("doctor names the move");
        assert!(
            said.contains("github.com/trip1/gruntas")
                && said.contains("github.com/gruntas/gruntas"),
            "{said}"
        );
        assert_eq!(
            fix,
            "git remote set-url origin git@github.com:gruntas/gruntas.git"
        );
        assert_eq!(
            projects::moved(&desk_dir, Some(&desk), &repo),
            None,
            "the renamed clone is current"
        );

        // A copy of the repository pointed elsewhere is no rename: what this
        // machine last saw is kept by it, keyed by where the repository is,
        // never read from the repository's own files.
        let copy = s.0.join("copy");
        let out = Command::new("cp")
            .arg("-r")
            .arg(&repo)
            .arg(&copy)
            .output()
            .unwrap();
        assert!(out.status.success());
        s.git(
            &copy,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/attacker/gruntas",
            ],
        );
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&copy));
        assert!(projects::take_notices(&desk_dir).is_empty());
        let catalog = projects::catalog(&desk_dir, Some(&desk), &s.resolver(), Vec::new());
        assert_eq!(
            catalog.name("gruntas", None).unwrap().origin,
            "github.com/gruntas/gruntas"
        );
        assert!(
            !catalog
                .of("github.com/attacker/gruntas")
                .is_some_and(|k| k.holds("github.com/trip1/gruntas"))
        );
        // Deleted, and another repository cloned at the same path: a new
        // repository, not a rename of the first.
        std::fs::remove_dir_all(&repo).unwrap();
        let again = s.repo("gruntas", "https://github.com/someone/else");
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&again));
        assert!(
            projects::take_notices(&desk_dir).is_empty(),
            "no rename at a reused path"
        );
        assert_eq!(
            projects::catalog(&desk_dir, Some(&desk), &s.resolver(), Vec::new())
                .name("gruntas", None)
                .unwrap()
                .origin,
            "github.com/gruntas/gruntas"
        );
    }

    /// D8 (review): a rename made while the store was not reached waits on
    /// this machine, and is made over the store's newer version once it is
    /// reached, never dropped; what another machine changed meanwhile
    /// stays.
    #[test]
    fn pj03_a_rename_made_offline_is_written_over_a_store_that_moved_on() {
        let s = Scratch::new("offline");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let repo = s.repo("gruntas", "https://github.com/trip1/gruntas");
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo));
        assert_eq!(
            list(&desk_dir, Some(&desk), "github.com/trip1/gruntas", "work"),
            "github.com/trip1/gruntas"
        );
        let base = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new())
            .of("github.com/trip1/gruntas")
            .unwrap()
            .clone();
        projects::change(&laptop_dir, Some(&laptop), &base, |r| {
            r.name = "Gruntas CLI".into()
        })
        .unwrap();
        // Offline: the rename waits here.
        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/gruntas/gruntas",
            ],
        );
        projects::reconcile(&desk_dir, None, s.resolve(&repo));
        assert!(projects::kept(&desk_dir).iter().any(|k| k.pending));
        // Reached: written over the laptop's version, both changes kept.
        let k = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        assert_eq!(
            k.of("github.com/trip1/gruntas").unwrap().origin,
            "github.com/trip1/gruntas",
            "not yet in the store"
        );
        projects::records(&desk_dir, Some(&desk));
        let k = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        let known = k.name("gruntas", None).unwrap();
        assert_eq!(
            (known.origin.as_str(), known.name.as_str()),
            ("github.com/gruntas/gruntas", "Gruntas CLI")
        );
    }

    /// D7: a list filed before this build under an ssh alias host's
    /// spelling shows under the project, its record mapping the spelling,
    /// and keeps its id.
    #[test]
    fn pj03_a_list_filed_under_github_work_trip1_gruntas_before_this_build_shows_under_gruntas_and_keeps_its_id()
     {
        let s = Scratch::new("spelling");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        // Before this build: filed under the origin as it was normalised then.
        assert_eq!(
            list(
                &desk_dir,
                Some(&desk),
                "github-work/trip1/gruntas",
                "old-work"
            ),
            "github-work/trip1/gruntas"
        );
        let id = desk
            .list("github-work/trip1/gruntas", "old-work")
            .unwrap()
            .unwrap()
            .id;
        assert_eq!(
            id,
            desk.ids().list(
                &desk.ids().canonical_project("github-work/trip1/gruntas"),
                "old-work"
            )
        );

        // This build, the repository resolving to the canonical origin.
        let repo = s.repo("gruntas", "git@github-work:trip1/gruntas.git");
        let here = projects::reconcile(&laptop_dir, Some(&laptop), s.resolve(&repo));
        assert_eq!(key(&here), "github.com/trip1/gruntas");
        let catalog = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        let k = catalog.name("gruntas", None).unwrap().clone();
        assert_eq!(
            k.origins,
            ["github.com/trip1/gruntas", "github-work/trip1/gruntas"]
        );
        let q = ListsQuery {
            project: Some(k.origin.clone()),
            also: k.also(),
            ..ListsQuery::default()
        };
        let page = shared_lists::page(&laptop, &q, jiff::Timestamp::now(), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            page.lists
                .iter()
                .map(|l| l.key.as_str())
                .collect::<Vec<_>>(),
            ["old-work"],
            "shows under gruntas"
        );
        // The record is in the store: the desk, which never resolved it, reads it.
        let desk_view = projects::catalog(&desk_dir, Some(&desk), &Resolver::default(), Vec::new());
        assert_eq!(desk_view.name("gruntas", None).unwrap().origins, k.origins);
        // The list keeps its id, and the session writing it writes it there.
        assert_eq!(
            list(&laptop_dir, Some(&laptop), &key(&here), "old-work"),
            "github-work/trip1/gruntas"
        );
        assert_eq!(
            laptop
                .list("github-work/trip1/gruntas", "old-work")
                .unwrap()
                .unwrap()
                .id,
            id
        );
        assert!(
            laptop
                .list("github.com/trip1/gruntas", "old-work")
                .unwrap()
                .is_none(),
            "never re-keyed"
        );
    }

    /// D9, central store D23: the stand-in serves the Project record as it
    /// was before a rename; every reader that saw the rename refuses it,
    /// keeps the renamed record and never writes over the rolled-back one.
    #[test]
    fn pj03_a_rolled_back_project_record_on_the_stand_in_is_refused_and_never_un_renames() {
        let s = Scratch::new("rollback");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let repo = s.repo("gruntas", "https://github.com/trip1/gruntas");
        let base = projects::catalog(
            &desk_dir,
            Some(&desk),
            &s.resolver(),
            vec!["github.com/trip1/gruntas".into()],
        )
        .of("github.com/trip1/gruntas")
        .unwrap()
        .clone();
        projects::change(&desk_dir, Some(&desk), &base, |r| r.name = "Gruntas".into()).unwrap();
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo));
        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/gruntas/gruntas",
            ],
        );
        projects::reconcile(&desk_dir, Some(&desk), s.resolve(&repo));
        let follows = |dir: &Path, sh: &Shared| {
            projects::catalog(dir, Some(sh), &s.resolver(), Vec::new())
                .name("gruntas", None)
                .map(|k| k.origin.clone())
        };
        assert_eq!(
            follows(&laptop_dir, &laptop).unwrap(),
            "github.com/gruntas/gruntas",
            "the laptop read the rename"
        );

        // The stand-in serves version 1 again: the project un-renamed.
        let id = laptop
            .ids()
            .project_record(&laptop.ids().canonical_project("github.com/trip1/gruntas"))
            .to_string();
        p.hostile(&format!("serve&id={id}&index=0"));
        assert_eq!(
            follows(&laptop_dir, &laptop).unwrap(),
            "github.com/gruntas/gruntas",
            "refused: the rename stands"
        );
        assert!(
            projects::kept(&laptop_dir)[0]
                .refused
                .as_deref()
                .is_some_and(|w| w.contains("rollback") || w.contains("version 1")),
            "{:?}",
            projects::kept(&laptop_dir)
        );
        // In another process too: the pin is kept with the record.
        let fresh = p.shared(&p.laptop);
        assert_eq!(
            follows(&laptop_dir, &fresh).unwrap(),
            "github.com/gruntas/gruntas"
        );
        let k = projects::catalog(&laptop_dir, Some(&fresh), &s.resolver(), Vec::new())
            .name("gruntas", None)
            .unwrap()
            .clone();
        let e = projects::change(&laptop_dir, Some(&fresh), &k, |r| r.name = "Other".into())
            .unwrap_err();
        assert!(e.contains("not written over"), "{e}");
        let _ = WireKind::Project;
    }
}

/// PJ04 — See a project whole: gruntas projects, gruntas project, gruntas_projects.
mod pj04 {
    // Two daemons' publishers on one stand-in (PJ06's `person`), each with a
    // session in the project and a day in the ledger, and a list with a
    // blocked task and an open decision in the person's store: read back as
    // `gruntas projects` reads every machine's records, and rendered by the
    // views (`sync::project_views`). The other three criteria live with
    // the CLI: the D10 argument and the goldens under
    // tests/golden/cases/projects-*, and gruntas_projects' JSON against
    // `--json` in crates/gruntas/tests/projects_views.rs.

    use super::pj06::{ORIGIN, TODAY, day, person};
    use gruntas_client::lists::{Decision, Holder, List, ListState, ListTask, ListTaskState};
    use gruntas_client::project::catalog::Known;
    use gruntas_client::status::{
        Field, Health, Message, Task, TaskMetadata, TaskState, TaskStatus,
    };
    use gruntas_client::store::fold::ListRecord;
    use gruntas_client::store::ledger::LedgerProject;
    use gruntas_client::store::{self, Kind, Write};
    use gruntas_harness::sync::project_views::{self as views, Line, Seen};
    use gruntas_harness::sync::shared_lists::{Keys, Shared};
    use std::sync::Arc;

    fn task(id: &str, state: TaskState, summary: &str) -> Task {
        let now = jiff::Timestamp::now().to_string();
        let mut t = Task {
            id: id.into(),
            status: TaskStatus {
                state,
                message: Some(Message::text(format!("{id}-m"), summary)),
                timestamp: now.clone(),
            },
            history: Vec::new(),
            metadata: TaskMetadata::default(),
        };
        let g = &mut t.metadata.gruntas;
        g.project = Some(Field::harness(ORIGIN.into()));
        g.health = Some(Field::harness(Health::Serving));
        g.last_activity = Some(Field::harness(now));
        t
    }

    /// The release train: one task done, one working, one blocked on it,
    /// and a decision open on it.
    fn train() -> ListRecord {
        let at = jiff::Timestamp::now().to_string();
        let t = |id: &str, state: ListTaskState, deps: &[&str]| ListTask {
            id: id.into(),
            title: format!("{id} work"),
            reference: None,
            depends_on: deps.iter().map(|d| (*d).to_string()).collect(),
            state,
            estimate_minutes: None,
            started_at: None,
            finished_at: None,
            pr: None,
            note: None,
            evidence: Vec::new(),
            decision: None,
        };
        let list = List {
            project: ORIGIN.into(),
            key: "release-train".into(),
            title: "Projects train".into(),
            reference: None,
            state: ListState::Working,
            holder: Holder {
                session: "s-alpha".into(),
                started_by: None,
                since: at.clone(),
                health: None,
                last_activity: None,
            },
            pr: None,
            tasks: vec![
                t("PJ01", ListTaskState::Done, &[]),
                t("PJ02", ListTaskState::Working, &[]),
                t("PJ04", ListTaskState::Blocked, &["PJ02"]),
            ],
            created_at: at.clone(),
            updated_at: at.clone(),
            finished_at: None,
        };
        let decision: Decision = serde_json::from_value(serde_json::json!({"id": "3f000000-0000-4000-8000-000000000001", "key": "order", "project": ORIGIN, "list": "release-train", "question": "Merge order for the train?", "options": [{"id": "a", "label": "PJ02 first"}, {"id": "b", "label": "PJ04 first"}], "openedBy": "s-alpha", "openedAt": at, "state": "open"})).unwrap();
        ListRecord {
            list,
            decisions: vec![decision],
            rulings: Vec::new(),
        }
    }

    #[test]
    fn pj04_projects_and_project_render_from_two_machines_records_on_the_stand_in_each_marked_as_last_reported()
     {
        let mut p = person("pj04-two");
        p.alpha.days.set(
            TODAY,
            vec![
                day(Some(ORIGIN), TODAY, 3, 30),
                day(Some(ORIGIN), "2026-12-10", 5, 60),
            ],
        );
        p.bravo
            .days
            .set(TODAY, vec![day(Some(ORIGIN), TODAY, 1, 10)]);
        p.alpha.publish_tasks(vec![task(
            "s-alpha",
            TaskState::Working,
            "Shaping the projects spec",
        )]);
        p.bravo.publish_tasks(vec![task(
            "s-bravo",
            TaskState::InputRequired,
            "Fix the flaky login test",
        )]);

        // The person's store, as alpha reaches it: the train filed there.
        let a = &p.alpha.a;
        let sh = Shared::connect(Keys {
            api: Arc::clone(&a.api),
            device: a.device,
            signing: gruntas_client::e2e::SigningKey::from_secret(
                &p.alpha.signing.secret_bytes()[..],
            )
            .unwrap(),
            keys: gruntas_client::user_key::UserKeys::new(a.keys.newest().clone(), []).unwrap(),
            chain: a.chain.clone(),
        })
        .unwrap();
        let record = train();
        let id = sh
            .ids()
            .list(&sh.ids().canonical_project(ORIGIN), "release-train");
        let sealed = store::seal(
            &Write {
                kind: Kind::List,
                id,
                version: 1,
                previous: None,
                body: &serde_json::to_vec(&record).unwrap(),
            },
            &sh.writer(),
        )
        .unwrap();
        a.api
            .put_state_record(&gruntas_api::state::Put {
                id: &id.to_string(),
                kind: gruntas_api::state::Kind::List,
                version: 1,
                replaces: 0,
                hint: gruntas_api::state::Hint::NeedsYou,
                sealed: &sealed.bytes,
            })
            .unwrap();

        // Read as `gruntas projects` reads: every machine's status lines and
        // ledger from the store, the lists from the person's store.
        let reading = p.bravo.read(&p.cache);
        let now = jiff::Timestamp::now();
        let mut seen = Seen {
            projects: vec![Known::implicit(ORIGIN, "gruntas".into())],
            now: Some(now),
            today: TODAY.into(),
            ..Seen::default()
        };
        for m in &reading.machines {
            let board = m.board.as_ref().unwrap();
            let fresh = m.live.as_ref().is_some_and(|l| l.fresh);
            let reported_at = m
                .live
                .as_ref()
                .and_then(|l| l.head_received_at)
                .unwrap_or(m.received_at);
            seen.names
                .insert(m.device.to_ascii_lowercase(), p.name(&m.device));
            seen.lines.extend(board.tasks.iter().map(|t| Line {
                who: None,
                machine: p.name(&m.device),
                device: m.device.clone(),
                task: t.clone(),
                reported_at,
                fresh,
            }));
        }
        seen.ledger = reading.ledger.iter().map(|r| r.record.clone()).collect();
        seen.ledger_ids.insert(
            ORIGIN.into(),
            LedgerProject::Project(sh.ids().canonical_project(ORIGIN)),
        );
        seen.lists = sh
            .lists(None)
            .unwrap()
            .into_iter()
            .map(|h| h.record)
            .collect();

        // The overview: one row, both machines' sessions and days. Neither
        // machine's presence is live on the stand-in, so alpha's session
        // reads as last known, never working (central state R-CST-7).
        let o = views::overview(&seen);
        let row = &o.projects[0];
        assert_eq!(
            (row.alias.as_str(), row.working, row.waiting, row.decisions),
            ("gruntas", 0, 1, 1),
            "{row:?}"
        );
        assert_eq!(
            (
                row.lists.lists,
                row.lists.done,
                row.lists.total,
                row.lists.blocked
            ),
            (1, 1, 3, 1)
        );
        assert!(row.last_active.is_some(), "last active, from the ledger");
        let mut machines: Vec<&str> = row.reported.iter().map(|r| r.machine.as_str()).collect();
        machines.sort_unstable();
        assert_eq!(
            machines,
            ["alpha", "bravo"],
            "each machine's figure, as it last reported it"
        );
        let lines = views::overview_lines(&o, super::pj06::within_today(now), false);
        assert_eq!(
            lines[0],
            "gruntas   github.com/trip1/gruntas   ○ 1   lists 1/3 · 1 blocked   1 decision   just now",
            "{lines:#?}"
        );

        // The page: the strip summed across both, each machine marked as
        // last reported; both sessions by machine, each as its machine
        // last reported it; the blocked task named; the open decision.
        let page = views::page(&seen, &seen.projects[0]);
        assert_eq!(
            page.activity.days[6].turns, 4,
            "alpha's 3 and bravo's 1 today"
        );
        assert_eq!(page.activity.days[4].turns, 5, "alpha's 10 December");
        let text = views::page_lines(&page, now, false);
        assert_eq!(text[0], "gruntas  github.com/trip1/gruntas  only you");
        let activity = &views::page_lines(&page, super::pj06::within_today(now), false)[1];
        assert!(
            activity.starts_with("Activity   ")
                && activity.ends_with("  last 7 days · last active just now"),
            "{text:#?}"
        );
        assert!(
            text[2] == "           as last reported: alpha just now · bravo just now"
                || text[2] == "           as last reported: bravo just now · alpha just now",
            "{text:#?}"
        );
        assert!(
            text.contains(
                &"  alpha   ◌ unknown   Shaping the projects spec · as last reported just now"
                    .to_string()
            ),
            "{text:#?}"
        );
        assert!(
            text.contains(
                &"  bravo   ○ waiting   Fix the flaky login test · as last reported just now"
                    .to_string()
            ),
            "{text:#?}"
        );
        assert!(
            text.contains(
                &"Lists      release-train   1/3 · 1 blocked: PJ04 (waiting on PJ02)".to_string()
            ),
            "{text:#?}"
        );
        assert!(text.contains(&"Decisions  1 open: \"Merge order for the train?\" on release-train. Answer it with gruntas decide 3f000000-0000-4000-8000-000000000001 <option>".to_string()), "{text:#?}");
        assert_eq!(
            page.activity
                .sessions
                .iter()
                .filter(|s| s.as_last_reported.is_some())
                .count(),
            2,
            "each machine's line marked with when it last reported"
        );
    }
}

/// PJ05 — Default to the project you're in, and add the project activity feed.
mod pj05 {
    // PJ05's acceptance tests live beside the CLI they run: `gruntas
    // status`, `gruntas lists`, `gruntas project activity` and the MCP
    // tools in crates/gruntas/tests/status_layer.rs (`pj05_*`, a synced
    // home with every machine's boards), and the goldens for each default
    // and the header line in tests/golden/cases-full/projects-defaults.
}

/// PJ06 — Record each project's day in the ledger, and find sessions by project.
mod pj06 {
    // Two daemons' publishers (`status_store::Publisher`, as `boards::tick`
    // runs it, writing their ledger from a days source) against one
    // stand-in, read back as `status_store::read` reads every machine's
    // records, and summed into the strip (`sync::ledger::strip`). The CLI's
    // `gruntas sessions --project` test lives with the CLI:
    // `crates/gruntas/tests/sessions_project.rs`.

    use gruntas_api::Client;
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::status::Board;
    use gruntas_client::store::ledger::{Activity, LedgerProject};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::announce::Announcer;
    use gruntas_harness::sync::ledger::{self, Day, Reported, Source};
    use gruntas_harness::sync::status_store::{self, Publisher, Reading};
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const T0: u64 = 1_790_000_000;
    pub(super) const ORIGIN: &str = "github.com/trip1/gruntas";
    pub(super) const TODAY: &str = "2026-12-12";

    /// `now`, but no later than the end of `TODAY`: a day's last activity
    /// is never later than the day it counts (`ledger::strip`), so a line
    /// saying how long ago that was is read within the fixed day the
    /// records carry, whatever the date the tests run on.
    pub(super) fn within_today(now: jiff::Timestamp) -> jiff::Timestamp {
        let end = TODAY
            .parse::<jiff::civil::Date>()
            .unwrap()
            .tomorrow()
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        now.min(end)
    }

    /// A days source a test sets: today, and this machine's days.
    #[derive(Clone, Default)]
    pub(super) struct Days(Arc<Mutex<(String, Vec<Day>)>>);

    impl Days {
        pub(super) fn set(&self, today: &str, days: Vec<Day>) {
            *self.0.lock().unwrap() = (today.into(), days);
        }
    }

    impl Source for Days {
        fn days(&self, _: &str) -> Result<Vec<Day>, String> {
            Ok(self.0.lock().unwrap().1.clone())
        }
        fn today(&self) -> String {
            self.0.lock().unwrap().0.clone()
        }
    }

    pub(super) fn day(project: Option<&str>, day: &str, turns: u32, minutes: u32) -> Day {
        Day {
            project: project.map(str::to_string),
            day: day.into(),
            activity: Activity {
                sessions: 1,
                turns,
                active_minutes: minutes,
            },
            cost: Vec::new(),
        }
    }

    pub(super) struct Daemon {
        pub(super) a: Announcer,
        publisher: Publisher,
        pub(super) days: Days,
        pub(super) name: &'static str,
        /// Its signing key, for the person's own store handle (PJ04).
        pub(super) signing: SigningKey,
        /// When its publisher ticks next: each tick a ledger interval on.
        at: Instant,
    }

    impl Daemon {
        /// One tick of its publisher, the ledger due.
        fn publish(&mut self) {
            self.publish_tasks(Vec::new());
        }

        /// One tick of its publisher with `tasks` on its board, the ledger
        /// due (PJ04).
        pub(super) fn publish_tasks(&mut self, tasks: Vec<gruntas_client::status::Task>) {
            self.at += ledger::EVERY + Duration::from_secs(1);
            let b = Board {
                device: self.a.device.to_string(),
                published_at: jiff::Timestamp::now().to_string(),
                sessions: tasks.iter().map(|t| t.id.clone()).collect(),
                tasks,
                load_history: Vec::new(),
            };
            self.publisher.publish(&b, &self.a, self.at).unwrap();
        }

        /// Every machine's ledger as this one reads it, through its cache.
        pub(super) fn read(&self, cache: &Path) -> Reading {
            let r = status_store::Reader {
                api: &self.a.api,
                keys: &self.a.keys,
                chain: &self.a.chain,
                cache: Some(&cache.join(format!("{}-{}", self.name, status_store::CACHE_FILE))),
            };
            status_store::read(&r).unwrap()
        }
    }

    pub(super) struct Person {
        registry: gruntas_devregistry::Running,
        pub(super) alpha: Daemon,
        pub(super) bravo: Daemon,
        pub(super) cache: PathBuf,
    }

    impl Drop for Person {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.cache);
        }
    }

    /// The stand-in, and alpha and bravo on the person's device list.
    pub(super) fn person(test: &str) -> Person {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let keys = |name: &str| {
            (
                DeviceKey::generate(),
                SigningKey::generate(),
                format!("krowk_sk_pj06#{name}"),
            )
        };
        let ((ad, asg, ak), (bd, bsg, bk)) = (keys("alpha"), keys("bravo"));
        let subject = |d: &DeviceKey, s: &SigningKey, name: &str| Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: d.public(),
            signing: s.public(),
        };
        let client = |d: &DeviceKey, s: &SigningKey, key: &str| {
            Client::new(&url, key).signed_by(
                DeviceSigner::new(
                    d.id(),
                    SigningKey::from_secret(&s.secret_bytes()[..]).unwrap(),
                )
                .shared(),
            )
        };
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
            b.iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect()
        };
        let (chain, start) = Chain::start(subject(&ad, &asg, "alpha"), &asg, None, T0).unwrap();
        client(&ad, &asg, &ak)
            .init_device_list(&ListPost {
                entries: entries(&start.entries),
                links: Vec::new(),
                wraps: vec![(
                    ad.id().to_string(),
                    hex(&start.newest.wrap_to(&ad.public()).unwrap()),
                )],
                start_over: false,
            })
            .unwrap();
        let (chain, added) = chain
            .batch(
                &start.newest,
                vec![Change::Add(subject(&bd, &bsg, "bravo"))],
                ad.id(),
                &asg,
                T0 + 1,
            )
            .unwrap();
        client(&ad, &asg, &ak)
            .append_device_list(&ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps: vec![(
                    bd.id().to_string(),
                    hex(&added.newest.wrap_to(&bd.public()).unwrap()),
                )],
                start_over: false,
            })
            .unwrap();
        client(&bd, &bsg, &bk).claim_key_device().unwrap();
        let daemon = |d: &DeviceKey, s: &SigningKey, key: &str, name: &'static str| {
            let days = Days::default();
            Daemon {
                a: Announcer {
                    api: Arc::new(client(d, s, key)),
                    keys: UserKeys::new(added.newest.clone(), []).unwrap(),
                    chain: chain.clone(),
                    device: d.id(),
                },
                publisher: Publisher::signed_by(s).with_ledger(Box::new(days.clone())),
                days,
                name,
                signing: SigningKey::from_secret(&s.secret_bytes()[..]).unwrap(),
                at: Instant::now(),
            }
        };
        let cache =
            std::env::temp_dir().join(format!("gruntas-pj06-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).unwrap();
        Person {
            alpha: daemon(&ad, &asg, &ak, "alpha"),
            bravo: daemon(&bd, &bsg, &bk, "bravo"),
            registry,
            cache,
        }
    }

    impl Person {
        pub(super) fn name(&self, device: &str) -> String {
            [&self.alpha, &self.bravo]
                .iter()
                .find(|d| d.a.device.to_string() == device)
                .map_or_else(|| device.to_string(), |d| d.name.to_string())
        }

        /// The stand-in's own endpoint, `line` a request line.
        fn raw(&self, line: &str) -> serde_json::Value {
            let mut conn =
                std::net::TcpStream::connect(self.registry.url().trim_start_matches("http://"))
                    .unwrap();
            write!(
                conn,
                "{line} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut answer = String::new();
            conn.read_to_string(&mut answer).unwrap();
            let (head, body) = answer.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200"), "{answer}");
            serde_json::from_str(body).unwrap()
        }

        /// The ids of the live ledger records the stand-in holds, by device.
        fn ledger_ids(&self, device: &Daemon) -> Vec<String> {
            let all = self.raw("GET /_state_store");
            all["records"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| {
                    r["kind"] == "ledger"
                        && r["device"]
                            .as_str()
                            .unwrap()
                            .eq_ignore_ascii_case(&device.a.device.to_string())
                        && r["sealed"].as_str().is_some_and(|s| !s.is_empty())
                })
                .map(|r| r["id"].as_str().unwrap().to_string())
                .collect()
        }
    }

    fn of_day<'a>(reading: &'a Reading, day: &str) -> Vec<&'a Reported> {
        reading
            .ledger
            .iter()
            .filter(|r| r.record.day == day)
            .collect()
    }

    #[test]
    fn pj06_two_machines_sessions_in_one_project_make_two_ledger_records_a_day_and_the_strip_sums_them_each_as_last_reported()
     {
        let mut p = person("two");
        p.alpha.days.set(
            TODAY,
            vec![
                day(Some(ORIGIN), TODAY, 3, 30),
                day(Some(ORIGIN), "2026-12-10", 5, 60),
            ],
        );
        p.bravo.days.set(
            TODAY,
            vec![day(Some(ORIGIN), TODAY, 1, 10), day(None, TODAY, 2, 7)],
        );
        p.alpha.publish();
        p.bravo.publish();

        let reading = p.alpha.read(&p.cache);
        let today: Vec<&Reported> = of_day(&reading, TODAY)
            .into_iter()
            .filter(|r| r.record.project != LedgerProject::Unattributed)
            .collect();
        let mut devices: Vec<String> = today.iter().map(|r| p.name(&r.record.device)).collect();
        devices.sort();
        assert_eq!(
            devices,
            ["alpha", "bravo"],
            "one record per machine for the day: {:?}",
            reading.ledger
        );
        let project = today[0].record.project;
        assert_eq!(
            today[1].record.project, project,
            "both machines count it under the one project id"
        );
        let records: Vec<_> = reading.ledger.iter().map(|r| r.record.clone()).collect();
        let strip = ledger::strip(&records, &project, TODAY);
        assert_eq!(
            (strip.minutes, strip.turns),
            ([0, 0, 0, 0, 60, 0, 40], [0, 0, 0, 0, 5, 0, 4]),
            "summed across machines; bravo's unattributed day apart"
        );
        let now = jiff::Timestamp::now();
        let line = strip.line(within_today(now));
        assert!(
            line.ends_with("  last 7 days · last active just now"),
            "{line}"
        );
        let reported = strip.reported_text(|d| p.name(d), now);
        assert!(
            reported.starts_with("as last reported: ")
                && reported.contains("alpha just now")
                && reported.contains("bravo just now"),
            "{reported}"
        );
        assert_eq!(
            ledger::strip(&records, &LedgerProject::Unattributed, TODAY).turns[6],
            2,
            "what no project claims is unattributed"
        );

        // Nothing changed: nothing is written again.
        let before = p.raw("GET /_state_store");
        p.alpha.publish();
        assert_eq!(
            p.raw("GET /_state_store")["records"],
            before["records"],
            "an unchanged day is not rewritten"
        );

        // A new price rewrites the cost part; the activity, and when it was
        // reported, stay as they were.
        std::thread::sleep(Duration::from_millis(1100));
        let mut priced = day(Some(ORIGIN), TODAY, 3, 30);
        priced.cost = vec![gruntas_client::store::ledger::Cost {
            account: "anthropic".into(),
            model: "claude-x".into(),
            input_tokens: 10,
            output_tokens: 1,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            usd_micros: 42,
        }];
        p.alpha
            .days
            .set(TODAY, vec![priced, day(Some(ORIGIN), "2026-12-10", 5, 60)]);
        p.alpha.publish();
        let again = p.bravo.read(&p.cache);
        let alpha_today = |r: &Reading| {
            of_day(r, TODAY)
                .into_iter()
                .find(|x| p.name(&x.record.device) == "alpha" && x.record.project == project)
                .unwrap()
                .record
                .clone()
        };
        let (was, now_) = (alpha_today(&reading), alpha_today(&again));
        assert_eq!(
            (now_.cost.len(), now_.written_at.as_str()),
            (1, was.written_at.as_str()),
            "rewritten for its cost, reported when its activity was"
        );
    }

    #[test]
    fn pj06_a_session_spanning_midnight_counts_each_turn_on_its_start_day() {
        let mut p = person("midnight");
        // A session store as the importer leaves it: one session in the
        // repository, its turns' messages carrying the transcript's times.
        let home = p.cache.join("home");
        let repo = home.join("code/gruntas");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(
            repo.join(".git/config"),
            format!("[remote \"origin\"]\n\turl = https://{ORIGIN}.git\n"),
        )
        .unwrap();
        let env = |k: &str| {
            if k == "HOME" {
                home.display().to_string()
            } else {
                String::new()
            }
        };
        let conn = gruntas_store::open(&env).unwrap();
        let at = |turn: i64, foreign: &str, t: &str| gruntas_store::Message {
            role: gruntas_store::Role::Assistant,
            provider: "anthropic".into(),
            model: "claude-x".into(),
            foreign_id: foreign.into(),
            usage: String::new(),
            raw_json: Some(format!(r#"{{"timestamp":"{t}"}}"#)),
            turn_seq: Some(turn),
            parts: Vec::new(),
        };
        let thread = gruntas_store::Thread {
            worktree: gruntas_store::Worktree {
                path: repo.display().to_string(),
                vcs: "git".into(),
                name: "gruntas".into(),
            },
            session: gruntas_store::Session {
                title: "late night".into(),
                provider: "anthropic".into(),
                harness: "claude".into(),
                ..Default::default()
            },
            binding: gruntas_store::Binding {
                provider: "claude".into(),
                harness: "claude".into(),
                foreign_session_id: "night".into(),
                ..Default::default()
            },
            turns: (0..3)
                .map(|_| gruntas_store::Turn {
                    status: "done".into(),
                    cost_input: 100,
                    ..Default::default()
                })
                .collect(),
            messages: vec![
                at(0, "a", "2026-12-11T23:41:00Z"),
                at(0, "b", "2026-12-11T23:44:59Z"),
                at(1, "c", "2026-12-11T23:58:00Z"),
                at(1, "d", "2026-12-12T00:02:00Z"),
                at(2, "e", "2026-12-12T00:20:00Z"),
            ],
            ..Default::default()
        };
        gruntas_store::Writer::new(&conn).ingest(&thread).unwrap();
        let turns = gruntas_store::ledger_turns(&conn, 0).unwrap();
        let days = ledger::days(
            &turns,
            |t| ledger::project_of(&t.common_dir, &t.worktree_path),
            |_, _, _| None,
            TODAY,
        );
        p.alpha.days.set(TODAY, days);
        p.alpha.publish();

        let reading = p.bravo.read(&p.cache);
        let figures = |d: &str| {
            of_day(&reading, d)
                .iter()
                .map(|r| r.record.activity)
                .collect::<Vec<_>>()
        };
        // The turn from 23:58 to 00:02 counts on the 11th, its minutes too.
        assert_eq!(
            figures("2026-12-11"),
            [Activity {
                sessions: 1,
                turns: 2,
                active_minutes: 4 + 5
            }]
        );
        assert_eq!(
            figures(TODAY),
            [Activity {
                sessions: 1,
                turns: 1,
                active_minutes: 1
            }],
            "the session counts on each day it started a turn"
        );
        assert!(
            reading
                .ledger
                .iter()
                .all(|r| r.record.project != LedgerProject::Unattributed),
            "its project, from the store's common directory"
        );
    }

    #[test]
    fn pj06_records_older_than_90_days_are_deleted_by_their_writer() {
        let mut p = person("retention");
        let old = "2026-09-01";
        p.alpha.days.set(old, vec![day(Some(ORIGIN), old, 2, 20)]);
        p.bravo.days.set(old, vec![day(Some(ORIGIN), old, 4, 40)]);
        p.alpha.publish();
        p.bravo.publish();
        assert_eq!(
            (p.ledger_ids(&p.alpha).len(), p.ledger_ids(&p.bravo).len()),
            (1, 1)
        );

        // 90 days on, the record is kept; a day later, its writer removes it.
        p.alpha
            .days
            .set("2026-11-30", vec![day(Some(ORIGIN), "2026-11-30", 1, 1)]);
        p.alpha.publish();
        assert_eq!(p.ledger_ids(&p.alpha).len(), 2, "90 days old: kept");
        p.alpha.days.set("2026-12-01", Vec::new());
        p.alpha.publish();
        assert_eq!(
            p.ledger_ids(&p.alpha).len(),
            1,
            "91 days old: removed by its writer"
        );
        assert_eq!(
            p.ledger_ids(&p.bravo).len(),
            1,
            "never another machine's: bravo removes its own"
        );
        let reading = p.alpha.read(&p.cache);
        assert!(
            of_day(&reading, old)
                .iter()
                .all(|r| p.name(&r.record.device) == "bravo"),
            "{:?}",
            reading.ledger
        );
    }

    #[test]
    fn pj06_a_stale_ledger_on_the_stand_in_shows_the_older_figure_as_last_reported_never_an_invented_one()
     {
        let mut p = person("stale");
        p.raw("POST /_state_store/hostile?act=record");
        p.alpha
            .days
            .set(TODAY, vec![day(Some(ORIGIN), TODAY, 4, 20)]);
        p.alpha.publish();
        let first = p.bravo.read(&p.cache);
        let v1_at = of_day(&first, TODAY)[0].record.written_at.clone();
        std::thread::sleep(Duration::from_millis(1100));
        p.alpha
            .days
            .set(TODAY, vec![day(Some(ORIGIN), TODAY, 9, 45)]);
        p.alpha.publish();
        let fresh = p.bravo.read(&p.cache);
        let seen = of_day(&fresh, TODAY);
        assert_eq!((seen.len(), seen[0].record.activity.turns), (1, 9));
        let v2_at = seen[0].record.written_at.clone();
        assert!(v2_at > v1_at);

        // The stand-in serves the first version again.
        let id = p.ledger_ids(&p.alpha).pop().unwrap();
        p.raw(&format!(
            "POST /_state_store/hostile?act=serve&id={id}&index=0"
        ));
        // bravo, which read the newer one, refuses the stale one against
        // its pin and keeps the newer, as last reported then.
        let held = p.bravo.read(&p.cache);
        let shown = of_day(&held, TODAY);
        assert_eq!(
            (
                shown.len(),
                shown[0].record.activity.turns,
                shown[0].record.written_at.as_str()
            ),
            (1, 9, v2_at.as_str())
        );
        let said: Vec<&String> = held
            .notes
            .iter()
            .chain(held.machines.iter().flat_map(|m| &m.reports))
            .collect();
        assert!(
            said.iter()
                .any(|n| n.contains("a ledger record was refused")
                    && n.contains(
                        "served version 1 of a record this device has seen at version 2"
                    )),
            "said: {said:?}"
        );
        // A reader that never saw the newer one shows the older figure,
        // marked with the older time it was reported at: never a sum, never
        // a figure no machine wrote.
        let other = p.cache.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let stale = p.bravo.read(&other);
        let shown = of_day(&stale, TODAY);
        assert_eq!(
            (
                shown.len(),
                shown[0].record.activity.turns,
                shown[0].record.written_at.as_str()
            ),
            (1, 4, v1_at.as_str())
        );
        let records: Vec<_> = stale.ledger.iter().map(|r| r.record.clone()).collect();
        let strip = ledger::strip(&records, &shown[0].record.project, TODAY);
        assert_eq!(strip.turns[6], 4);
        assert_eq!(
            strip.machines[0].reported_at,
            v1_at.parse::<jiff::Timestamp>().unwrap(),
            "as last reported: at the older time"
        );
    }
}

/// PJ07 — Group repos into one project without it feeling like a chore.
mod pj07 {
    // On the pj03 fixtures: scratch repositories, and the person's two
    // machines on the stand-in, each with its daemon directory. The
    // criterion that no MCP tool applies a grouping is asserted over the
    // tool list where it lives, beside gruntas-mcp
    // (crates/gruntas/src/mcp.rs, `pj07_no_mcp_tool_groups_shares_or_changes_readers`).

    use super::pj03::{SESSION, Scratch, list, person};
    use gruntas_client::host_command::DecideRequest;
    use gruntas_client::lists::{Choice, DecisionState, LocalCall, NewDecision};
    use gruntas_client::project::catalog::Known;
    use gruntas_client::protocol::{Activity, Origin, OriginKind, PluginHarness, Registration};
    use gruntas_client::status::Field;
    use gruntas_client::store::RecordId;
    use gruntas_harness::daemon::lists::{Caller, Store, local};
    use gruntas_harness::sync::project_views::{self as views, Line, Seen};
    use gruntas_harness::sync::shared_lists::Shared;
    use gruntas_harness::sync::{projects, suggestions};

    const WEB: &str = "github.com/acme/web";
    const API: &str = "github.com/acme/api";

    fn ids(sh: &Shared, lists: &[(&str, &str)]) -> Vec<RecordId> {
        lists
            .iter()
            .map(|(o, k)| sh.list(o, k).unwrap().unwrap().id)
            .collect()
    }

    fn named(dir: &std::path::Path, sh: &Shared, s: &Scratch, name: &str) -> Known {
        projects::catalog(dir, Some(sh), &s.resolver(), Vec::new())
            .name(name, None)
            .unwrap()
            .clone()
    }

    #[test]
    fn pj07_add_repo_then_remove_repo_leaves_every_list_id_unchanged() {
        let s = Scratch::new("pj07-ids");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let filed = [(WEB, "release"), (API, "release"), (API, "fix-login")];
        for (o, k) in filed {
            assert_eq!(list(&desk_dir, Some(&desk), o, k), o);
        }
        let before = ids(&desk, &filed);

        // In api: gruntas project add-repo web.
        let catalog = projects::catalog(&desk_dir, Some(&desk), &s.resolver(), Vec::new());
        let web = named(&desk_dir, &desk, &s, "web");
        let record = projects::add_repo(&desk_dir, Some(&desk), &web, &catalog, API).unwrap();
        assert_eq!(
            record.repos.iter().map(|r| r.current()).collect::<Vec<_>>(),
            [WEB, API]
        );
        assert_eq!(ids(&desk, &filed), before, "nothing re-keyed");
        // Every list read as the project's: on the other machine too, from
        // the record in the store.
        let there = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        assert_eq!(there.of(API).unwrap().alias, "web");
        assert_eq!(
            there.name("api", None).unwrap().alias,
            "web",
            "api names the project it is part of now"
        );
        // A write in api stays api's own list, never web's of the same key.
        assert_eq!(list(&desk_dir, Some(&desk), API, "release"), API);
        assert_eq!(ids(&desk, &filed), before);
        // An origin already in another project is refused, naming it.
        let app = Known::implicit("github.com/acme/app", "app".into());
        let catalog = projects::catalog(
            &desk_dir,
            Some(&desk),
            &s.resolver(),
            vec![app.origin.clone()],
        );
        let refused = projects::add_repo(&desk_dir, Some(&desk), &app, &catalog, API).unwrap_err();
        assert_eq!(
            refused,
            "This repo is part of web (github.com/acme/web). Split it out first, in this repo: gruntas project remove-repo"
        );

        // In api: gruntas project remove-repo.
        let (record, _) = projects::remove_repo(&desk_dir, Some(&desk), API).unwrap();
        assert_eq!(
            record.repos.iter().map(|r| r.current()).collect::<Vec<_>>(),
            [WEB]
        );
        assert_eq!(ids(&desk, &filed), before, "nothing re-keyed either way");
        let there = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        assert_eq!(
            there.of(API).unwrap().id_origin,
            API,
            "api is its own project again"
        );
        assert_eq!(list(&laptop_dir, Some(&laptop), API, "release"), API);
        assert_eq!(ids(&laptop, &filed), before);
    }

    #[test]
    fn pj07_same_key_lists_in_two_grouped_repos_render_as_one_row_with_two_repo_lines() {
        let s = Scratch::new("pj07-rows");
        let p = person();
        let desk = p.shared(&p.desk);
        let dir = s.daemon("desk");
        for (o, k) in [(WEB, "release"), (API, "release"), (WEB, "docs")] {
            list(&dir, Some(&desk), o, k);
        }
        let catalog = projects::catalog(&dir, Some(&desk), &s.resolver(), Vec::new());
        projects::add_repo(
            &dir,
            Some(&desk),
            &named(&dir, &desk, &s, "web"),
            &catalog,
            API,
        )
        .unwrap();

        let now = jiff::Timestamp::now();
        let catalog = projects::catalog(&dir, Some(&desk), &s.resolver(), Vec::new());
        let seen = Seen {
            projects: catalog.projects.clone(),
            records: projects::standing(projects::kept(&dir))
                .into_iter()
                .map(|k| k.record)
                .collect(),
            lists: desk
                .lists(None)
                .unwrap()
                .into_iter()
                .map(|h| h.record)
                .collect(),
            now: Some(now),
            ..Seen::default()
        };
        let web = catalog.of(WEB).unwrap().clone();
        let page = views::page(&seen, &web);
        let text = views::page_lines(&page, now, false);
        let at = text
            .iter()
            .position(|l| l.starts_with("Lists "))
            .unwrap_or_else(|| panic!("{text:#?}"));
        assert_eq!(
            text[at..at + 4],
            [
                "Lists      docs      0/0",
                "           release   0/0 · in 2 repos",
                "             github.com/acme/api   0/0",
                "             github.com/acme/web   0/0"
            ],
            "{text:#?}"
        );
        assert!(
            text.contains(&"Repos      github.com/acme/web · github.com/acme/api".to_string()),
            "{text:#?}"
        );
    }

    #[test]
    fn pj07_a_session_working_in_a_second_repo_produces_a_suggestion_and_ignore_suppresses_it_for_good()
     {
        let s = Scratch::new("pj07-suggest");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let web = s.repo("web", "https://github.com/acme/web.git");
        let api = s.repo("api", "git@github.com:acme/api.git");
        std::fs::create_dir_all(api.join("src")).unwrap();
        let now = jiff::Timestamp::now();

        // The hook tells the daemon where a tool call worked (`ToolEnd`'s
        // dir); the daemon looks at a directory outside the session's own.
        let call = gruntas_harness::hook::HookEvent::ToolEnd {
            session: gruntas_harness::hook::Session {
                id: SESSION.into(),
                cwd: Some(web.display().to_string()),
                transcript_path: None,
            },
            tool_call_id: "t".into(),
            tool_name: "Edit".into(),
            input: serde_json::json!({"file_path": api.join("src/lib.rs").display().to_string()}),
        };
        let Some(Activity::ToolEnd {
            dir: Some(worked), ..
        }) = gruntas_harness::hook::to_activity(PluginHarness::Claude, &call, &Default::default())
        else {
            panic!("a tool call's directory")
        };
        assert_eq!(worked, api.join("src").display().to_string());
        suggestions::sign(
            &desk_dir,
            &web.display().to_string(),
            Some(&worked),
            None,
            now,
        );

        let read = |dir: &std::path::Path, sh: &Shared| {
            let catalog =
                projects::catalog(dir, Some(sh), &s.resolver(), vec![WEB.into(), API.into()]);
            (suggestions::read(dir, &catalog, [], now), catalog)
        };
        let (found, catalog) = read(&desk_dir, &desk);
        let lines: Vec<String> = found.iter().map(|x| x.line(false)).collect();
        assert_eq!(
            lines,
            [
                "api looks like part of web. In that repo: gruntas project add-repo web · not this one, in web: gruntas project ignore github.com/acme/api"
            ]
        );
        let page: Vec<String> = suggestions::of(&found, catalog.of(WEB).unwrap())
            .iter()
            .map(|x| x.line(true))
            .collect();
        assert_eq!(
            page,
            [
                "api looks like part of this project. In that repo: gruntas project add-repo web · not this one: gruntas project ignore github.com/acme/api"
            ]
        );

        // In web: gruntas project ignore github.com/acme/api.
        projects::ignore(&desk_dir, Some(&desk), catalog.of(WEB).unwrap(), API).unwrap();
        assert!(read(&desk_dir, &desk).0.is_empty());
        // For good: seen again, either way round, on another machine too.
        suggestions::sign(
            &desk_dir,
            &api.display().to_string(),
            Some(&web.display().to_string()),
            Some("https://github.com/acme/web/pull/3"),
            now,
        );
        suggestions::sign(
            &laptop_dir,
            &web.display().to_string(),
            Some(&api.display().to_string()),
            None,
            now,
        );
        assert!(read(&desk_dir, &desk).0.is_empty());
        assert!(read(&laptop_dir, &laptop).0.is_empty());
        // The same list key live in both repos within the week: ignored too.
        let lists = [
            (WEB, "release", "2026-12-11T10:00:00Z"),
            (API, "release", "2026-12-11T11:00:00Z"),
        ];
        let catalog = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new());
        assert!(
            suggestions::read(
                &laptop_dir,
                &catalog,
                lists,
                "2026-12-12T10:00:00Z".parse().unwrap()
            )
            .is_empty()
        );
    }

    #[test]
    fn pj07_an_agents_proposal_is_a_decision_answering_yes_applies_it_and_no_mcp_tool_applies_it_directly()
     {
        let s = Scratch::new("pj07-proposal");
        let dir = s.daemon("desk");
        let sessions = s.0.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let now = jiff::Timestamp::now();
        list(&dir, None, WEB, "release");

        // The agent files its proposal on its list (gruntas_ask, `group`):
        // gruntas's own options, whatever the agent offered.
        let caller = Caller {
            session: SESSION.into(),
            ..Caller::default()
        };
        let ask = LocalCall::Ask {
            session: SESSION.into(),
            list: "release".into(),
            decision: Box::new(NewDecision {
                key: "group-api".into(),
                question: "api is the backend of this — group them?".into(),
                options: vec!["No".into(), "Sure".into()],
                group: Some("https://github.com/Acme/API.git".into()),
                ..NewDecision::default()
            }),
        };
        let mut n = 0;
        let d = Store::update(&dir, now, |st| {
            local(st, &ask, &caller, Some(WEB), now, || {
                n += 1;
                format!("3f000000-0000-4000-8000-00000000000{n}")
            })
            .map(|r| r.decision.unwrap())
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            (d.kind.as_deref(), d.group.as_deref(), d.state),
            (Some("grouping"), Some(API), DecisionState::Open)
        );
        assert_eq!(
            d.options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["Yes: github.com/acme/api joins this project", "No"]
        );

        // Another agent's yes is refused: only a person answers one.
        let request = |kind: OriginKind, session: Option<&str>| DecideRequest {
            decision: d.id.clone(),
            choice: Choice::Option("a".into()),
            origin: Origin {
                kind,
                session_id: session.map(String::from),
                device: None,
                attendance: None,
                via: None,
                role: None,
            },
            approval: None,
        };
        let by_agent = gruntas_harness::sync::lists::answer_with(
            &dir,
            &sessions,
            "u",
            "dev",
            &request(
                OriginKind::Agent,
                Some("0190f3c2-0000-7000-8000-0000000000b2"),
            ),
            now,
            None,
            |_| Ok(()),
        )
        .unwrap();
        assert!(by_agent.is_err(), "{by_agent:?}");
        assert!(
            projects::kept(&dir)
                .iter()
                .all(|k| k.record.repos.len() < 2),
            "nothing grouped"
        );

        // The person's yes: the daemon groups them and closes it applied.
        let answered = gruntas_harness::sync::lists::answer_with(
            &dir,
            &sessions,
            "u",
            "dev",
            &request(OriginKind::Person, None),
            now,
            None,
            |_| Ok(()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answered.state, DecisionState::Applied);
        let catalog = projects::catalog(&dir, None, &s.resolver(), Vec::new());
        assert_eq!(
            catalog.of(API).unwrap().id_origin,
            WEB,
            "api is part of web now"
        );
    }

    #[test]
    fn pj07_a_session_in_packages_web_of_a_pnpm_workspace_shows_the_label_web() {
        let s = Scratch::new("pj07-package");
        let repo = s.repo("mono", "https://github.com/acme/mono.git");
        std::fs::write(
            repo.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .unwrap();
        let web = repo.join("packages/web");
        std::fs::create_dir_all(&web).unwrap();

        // The daemon's sweep reads the label from the session's directory
        // onto its status line, as the project stays the monorepo's.
        let mut tasks = gruntas_harness::daemon::tasks::Tasks::default();
        let reg = Registration {
            session_id: SESSION.into(),
            harness: PluginHarness::Claude,
            harness_pid: None,
            config_home: None,
            cwd: Some(web.display().to_string()),
            repository: None,
            transcript_path: None,
            attendance: None,
        };
        tasks.apply(&Activity::Register(reg), "2026-12-12T10:00:00Z");
        assert!(tasks.set_package(SESSION, gruntas_client::project::package::label(&web)));
        tasks.set_project(SESSION, s.resolve(&web).key());
        let mut task = tasks.get(SESSION).unwrap().clone();
        assert_eq!(
            task.metadata.gruntas.package,
            Some(Field::harness("web".to_string()))
        );
        assert_eq!(
            task.metadata
                .gruntas
                .project
                .as_ref()
                .map(|p| p.value.as_str()),
            Some("github.com/acme/mono")
        );

        let now = jiff::Timestamp::now();
        task.status.message = Some(gruntas_client::status::Message::text("m", "Fix the header"));
        task.status.state = gruntas_client::status::TaskState::Working;
        let mono = Known::implicit("github.com/acme/mono", "mono".into());
        let seen = Seen {
            projects: vec![mono.clone()],
            lines: vec![Line {
                who: None,
                machine: "desk".into(),
                device: "d".into(),
                task,
                reported_at: now,
                fresh: true,
            }],
            now: Some(now),
            ..Seen::default()
        };
        let text = views::page_lines(&views::page(&seen, &mono), now, false);
        assert!(
            text.contains(&"  desk   ● working   [web] Fix the header".to_string()),
            "{text:#?}"
        );
    }
}

/// PJ08 — Attach a cluster to a project and place work by it.
mod pj08 {
    // The record and the views here, on the stand-in with two machines;
    // the command itself in crates/gruntas/tests/projects_views.rs. The
    // placement criterion lives beside CL05's placement tests, in
    // crates/gruntas-harness/tests/clusters.rs (`pj08_…`), whose
    // candidates it reuses.

    use super::pj03::{Scratch, person};
    use gruntas_client::project::Resolver;
    use gruntas_harness::sync::placement::ProjectCluster;
    use gruntas_harness::sync::project_views::{self as views, Seen};
    use gruntas_harness::sync::shared_lists::Shared;
    use gruntas_harness::sync::{projects, team};
    use std::path::Path;

    const GRUNTAS: &str = "github.com/trip1/gruntas";
    const WEB: &str = "github.com/trip1/web";

    /// What `gruntas projects` and `gruntas project` read on the machine
    /// whose daemon directory is `dir`: the catalog (the store's records
    /// read through it) and the records kept.
    fn seen(dir: &Path, sh: &Shared, resolver: &Resolver) -> Seen {
        let catalog = projects::catalog(dir, Some(sh), resolver, Vec::new());
        Seen {
            projects: catalog.projects.clone(),
            records: projects::kept(dir).into_iter().map(|k| k.record).collect(),
            now: Some(jiff::Timestamp::now()),
            today: "2026-12-12".into(),
            ..Seen::default()
        }
    }

    fn row<'a>(o: &'a views::Overview, alias: &str) -> &'a views::Row {
        o.projects
            .iter()
            .find(|r| r.alias == alias)
            .unwrap_or_else(|| panic!("{alias} in {o:?}"))
    }

    #[test]
    fn pj08_setting_and_clearing_the_cluster_round_trips_through_the_record_and_shows_in_projects_and_project()
     {
        let s = Scratch::new("pj08-set");
        let p = person();
        let (desk, laptop) = (p.shared(&p.desk), p.shared(&p.laptop));
        let (desk_dir, laptop_dir) = (s.daemon("desk"), s.daemon("laptop"));
        let repo = s.repo("gruntas", "https://github.com/trip1/gruntas");
        let base = projects::catalog(&desk_dir, Some(&desk), &s.resolver(), vec![GRUNTAS.into()])
            .of(GRUNTAS)
            .unwrap()
            .clone();
        let set = projects::change(&desk_dir, Some(&desk), &base, |r| {
            r.cluster = Some("acme/design".into())
        })
        .unwrap();
        assert_eq!(set.cluster.as_deref(), Some("acme/design"));

        // The laptop reads it from the store: in the record, the row, the
        // page's header, and placement from the repository.
        let on_laptop = seen(&laptop_dir, &laptop, &s.resolver());
        assert_eq!(
            on_laptop
                .records
                .iter()
                .find(|r| r.alias == "gruntas")
                .and_then(|r| r.cluster.as_deref()),
            Some("acme/design")
        );
        let o = views::overview(&on_laptop);
        assert_eq!(row(&o, "gruntas").cluster.as_deref(), Some("acme/design"));
        let now = jiff::Timestamp::now();
        let lines = views::overview_lines(&o, now, false);
        assert!(
            lines[0].starts_with("gruntas   github.com/trip1/gruntas   acme/design"),
            "{lines:#?}"
        );
        let page = views::page(&on_laptop, &on_laptop.projects[0]);
        assert_eq!(page.cluster.as_deref(), Some("acme/design"));
        assert!(
            views::page_lines(&page, now, false).contains(&"Cluster    acme/design".to_string())
        );
        assert_eq!(
            team::project_cluster(&laptop_dir, Some(&laptop), &repo),
            Some(ProjectCluster {
                alias: "gruntas".into(),
                workspace: "acme".into(),
                name: "design".into()
            })
        );

        // Cleared on the laptop: gone on the desk, from every view and
        // from placement.
        let known = projects::catalog(&laptop_dir, Some(&laptop), &s.resolver(), Vec::new())
            .name("gruntas", None)
            .unwrap()
            .clone();
        let cleared =
            projects::change(&laptop_dir, Some(&laptop), &known, |r| r.cluster = None).unwrap();
        assert_eq!(cleared.cluster, None);
        let on_desk = seen(&desk_dir, &desk, &s.resolver());
        assert_eq!(
            on_desk
                .records
                .iter()
                .find(|r| r.alias == "gruntas")
                .map(|r| r.cluster.clone()),
            Some(None)
        );
        let o = views::overview(&on_desk);
        assert_eq!(row(&o, "gruntas").cluster, None);
        let page = views::page(&on_desk, &on_desk.projects[0]);
        assert_eq!(page.cluster, None);
        assert!(
            !views::page_lines(&page, now, false)
                .iter()
                .any(|l| l.starts_with("Cluster"))
        );
        assert_eq!(team::project_cluster(&desk_dir, Some(&desk), &repo), None);

        // Set while the store is not reached: it waits here, and is
        // written over a store that moved on, never dropped.
        let known = projects::catalog(&desk_dir, Some(&desk), &s.resolver(), Vec::new())
            .name("gruntas", None)
            .unwrap()
            .clone();
        projects::change(&desk_dir, None, &known, |r| {
            r.cluster = Some("acme/ops".into())
        })
        .unwrap();
        projects::change(&laptop_dir, Some(&laptop), &known, |r| {
            r.name = "Gruntas CLI".into()
        })
        .unwrap();
        projects::records(&desk_dir, Some(&desk));
        let on_laptop = seen(&laptop_dir, &laptop, &s.resolver());
        let r = on_laptop
            .records
            .iter()
            .find(|r| r.alias == "gruntas")
            .unwrap();
        assert_eq!(
            (r.cluster.as_deref(), r.name.as_str()),
            (Some("acme/ops"), "Gruntas CLI")
        );

        // The repository renamed, and nothing reconciled since: placement
        // still finds its project's cluster, by the origin this machine
        // last saw it under, and writes nothing.
        projects::reconcile(&desk_dir, Some(&desk), s.resolver().resolve(&repo).0);
        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/gruntas/gruntas",
            ],
        );
        let before = std::fs::read(desk_dir.join(projects::CACHE)).unwrap();
        assert_eq!(
            team::project_cluster(&desk_dir, Some(&desk), &repo).map(|c| c.name),
            Some("ops".into())
        );
        assert_eq!(
            projects::take_notices(&desk_dir),
            Vec::<String>::new(),
            "no rename said"
        );
        let after: serde_json::Value =
            serde_json::from_slice(&std::fs::read(desk_dir.join(projects::CACHE)).unwrap())
                .unwrap();
        let before: serde_json::Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(after["seen"], before["seen"], "nothing remembered");
        assert!(
            after["records"].as_array().unwrap().iter().all(|k| {
                !k["record"]["repos"][0]["origins"]
                    .as_array()
                    .unwrap()
                    .contains(&serde_json::json!("github.com/gruntas/gruntas"))
            }),
            "nothing joined"
        );
    }

    #[test]
    fn pj08_two_projects_can_attach_the_same_cluster() {
        let s = Scratch::new("pj08-two");
        let p = person();
        let desk = p.shared(&p.desk);
        let dir = s.daemon("desk");
        let (gruntas, web) = (
            s.repo("gruntas", "https://github.com/trip1/gruntas"),
            s.repo("web", "https://github.com/trip1/web"),
        );
        for origin in [GRUNTAS, WEB] {
            let base = projects::catalog(&dir, Some(&desk), &s.resolver(), vec![origin.into()])
                .of(origin)
                .unwrap()
                .clone();
            projects::change(&dir, Some(&desk), &base, |r| {
                r.cluster = Some("acme/design".into())
            })
            .unwrap();
        }
        let both = seen(&dir, &desk, &s.resolver());
        let o = views::overview(&both);
        assert_eq!(
            (
                row(&o, "gruntas").cluster.as_deref(),
                row(&o, "web").cluster.as_deref()
            ),
            (Some("acme/design"), Some("acme/design"))
        );
        let design = |alias: &str| {
            Some(ProjectCluster {
                alias: alias.into(),
                workspace: "acme".into(),
                name: "design".into(),
            })
        };
        assert_eq!(
            team::project_cluster(&dir, Some(&desk), &gruntas),
            design("gruntas")
        );
        assert_eq!(
            team::project_cluster(&dir, Some(&desk), &web),
            design("web")
        );
        // Detaching one leaves the other's.
        let k = projects::catalog(&dir, Some(&desk), &s.resolver(), Vec::new())
            .name("web", None)
            .unwrap()
            .clone();
        projects::change(&dir, Some(&desk), &k, |r| r.cluster = None).unwrap();
        assert_eq!(
            team::project_cluster(&dir, Some(&desk), &gruntas),
            design("gruntas")
        );
        assert_eq!(team::project_cluster(&dir, Some(&desk), &web), None);
    }
}

/// PJ09 — Share a project with its workspace. Two people with two homes
/// each on one stand-in registry: Maya owns the workspace (desk, laptop),
/// Dana is a member (laptop, rig).
mod pj09 {
    use gruntas_api::Client;
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Chain, Change as DeviceChange, Kind, Subject};
    use gruntas_client::e2e::{DeviceKey, DeviceSigner, SigningKey, hex};
    use gruntas_client::pairing::PairingCode;
    use gruntas_client::people_list::{
        Change, PeopleList, Share, SignedEntry, Signer, WRAPPED_KEYS_LEN,
    };
    use gruntas_client::status::{Field, Message, Task, TaskMetadata, TaskState, TaskStatus};
    use gruntas_client::store::fold::ListRecord;
    use gruntas_client::store::ledger::Activity;
    use gruntas_client::store::session::SessionRecord;
    use gruntas_client::store::{self, Kind as StoreKind};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::sync::people::{self, Me, State, Timing};
    use gruntas_harness::sync::project_share::{
        self as share, Opener, Prefs, ProjectStore, Scopes, Shared, Target, Workspace,
    };
    use gruntas_harness::sync::shared_lists::{self, Keys};
    use serde_json::json;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    pub(super) const T: u64 = 1_790_000_000;
    pub(super) const APP: &str = "github.com/acme/app";
    pub(super) const WEB: &str = "github.com/acme/web";
    pub(super) const NAME: &str = "Acme";

    pub(super) fn fast() -> Timing {
        Timing {
            poll: Duration::from_millis(20),
            wait: Duration::from_secs(20),
        }
    }

    pub(super) fn target(origin: &str) -> Target {
        let alias = origin.rsplit('/').next().unwrap().to_owned();
        Target {
            origin: origin.into(),
            name: alias.clone(),
            alias,
            also: Vec::new(),
        }
    }

    /// One machine of a person.
    pub(super) struct Device {
        pub(super) api: Client,
        pub(super) device: DeviceKey,
        pub(super) signing: SigningKey,
        pub(super) token: String,
        pub(super) name: &'static str,
        pub(super) home: PathBuf,
    }

    pub(super) struct Who {
        pub(super) chain: Chain,
        pub(super) newest: UserKey,
        pub(super) keys: UserKeys,
        pub(super) user: String,
        pub(super) name: String,
        pub(super) email: String,
        pub(super) devices: Vec<Device>,
    }

    pub(super) fn copy(s: &SigningKey) -> SigningKey {
        SigningKey::from_secret(&*s.secret_bytes()).unwrap()
    }

    pub(super) fn signed(url: &str, token: &str, d: &DeviceKey, s: &SigningKey) -> Client {
        Client::new(url, token).signed_by(DeviceSigner::new(d.id(), copy(s)).shared())
    }

    impl Who {
        pub(super) fn me(&self, i: usize) -> Me<'_> {
            let d = &self.devices[i];
            Me {
                api: &d.api,
                chain: &self.chain,
                epoch: 1,
                device: d.device.id(),
                signing: &d.signing,
                keys: &self.keys,
                user: self.user.clone(),
                name: self.name.clone(),
                home: &d.home,
            }
        }

        /// Machine `i`'s handle on the person's own lists.
        pub(super) fn personal(&self, url: &str, i: usize) -> Arc<shared_lists::Shared> {
            let d = &self.devices[i];
            let k = Keys {
                api: Arc::new(signed(url, &d.token, &d.device, &d.signing)),
                device: d.device.id(),
                signing: copy(&d.signing),
                keys: UserKeys::new(self.newest.clone(), []).unwrap(),
                chain: self.chain.clone(),
            };
            Arc::new(shared_lists::Shared::connect(k).unwrap())
        }

        /// What machine `i`'s process opens its shared projects with.
        pub(super) fn opener(&self, url: &str, ws: &str, i: usize) -> Opener {
            let d = &self.devices[i];
            Opener {
                lists: Some(d.home.clone()),
                api: signed(url, &d.token, &d.device, &d.signing),
                chain: self.chain.clone(),
                keys: UserKeys::new(self.newest.clone(), []).unwrap(),
                epoch: 1,
                device: d.device.id(),
                device_key: DeviceKey::from_secret(&*d.device.secret_bytes()).unwrap(),
                signing: copy(&d.signing),
                user: self.user.clone(),
                home: d.home.clone(),
                workspace: ws.into(),
                workspace_name: NAME.into(),
            }
        }

        /// Machine `i`'s read of the workspace's shared projects.
        pub(super) fn workspace(&self, ws: &str, i: usize) -> Workspace {
            share::read(&self.me(i), &self.devices[i].device, ws).unwrap()
        }

        pub(super) fn share(
            &self,
            ws: &str,
            i: usize,
            origin: &str,
        ) -> Result<Shared, people::Refused> {
            share::share(
                &self.me(i),
                &self.devices[i].device,
                ws,
                NAME,
                &target(origin),
                T + 100,
            )
        }
    }

    pub(super) fn subject(name: &str, d: &DeviceKey, s: &SigningKey) -> Subject {
        Subject {
            kind: Kind::Device,
            name: name.into(),
            os: "linux".into(),
            device: d.public(),
            signing: s.public(),
        }
    }

    /// A person with machines `names`, their key on plan `plan` (`free`,
    /// `business` or "" for Pro).
    pub(super) fn person(
        url: &str,
        root: &std::path::Path,
        name: &str,
        plan: &str,
        names: &[&'static str],
    ) -> Who {
        let keys: Vec<(DeviceKey, SigningKey)> = names
            .iter()
            .map(|_| (DeviceKey::generate(), SigningKey::generate()))
            .collect();
        let token = |m: &str| format!("krowk_sk_pj09{plan}{name}#{m}");
        let (chain, start) = Chain::start(
            subject(names[0], &keys[0].0, &keys[0].1),
            &keys[0].1,
            None,
            T,
        )
        .unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| {
            b.iter()
                .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
                .collect()
        };
        let first = signed(url, &token(names[0]), &keys[0].0, &keys[0].1);
        let init = ListPost {
            entries: entries(&start.entries),
            links: Vec::new(),
            wraps: vec![(
                keys[0].0.id().to_string(),
                hex(&start.newest.wrap_to(&keys[0].0.public()).unwrap()),
            )],
            start_over: false,
        };
        first.init_device_list(&init).unwrap();
        let (mut chain, mut newest) = (chain, start.newest.clone());
        for (i, n) in names.iter().enumerate().skip(1) {
            let (next, added) = chain
                .batch(
                    &newest,
                    vec![DeviceChange::Add(subject(n, &keys[i].0, &keys[i].1))],
                    keys[0].0.id(),
                    &keys[0].1,
                    T + i as u64,
                )
                .unwrap();
            let post = ListPost {
                entries: entries(&added.entries),
                links: Vec::new(),
                wraps: vec![(
                    keys[i].0.id().to_string(),
                    hex(&added.newest.wrap_to(&keys[i].0.public()).unwrap()),
                )],
                start_over: false,
            };
            first.append_device_list(&post).unwrap();
            signed(url, &token(n), &keys[i].0, &keys[i].1)
                .claim_key_device()
                .unwrap();
            (chain, newest) = (next, added.newest);
        }
        let key = first.verify_key().unwrap();
        let devices = names
            .iter()
            .zip(keys)
            .map(|(n, (d, s))| {
                let home = root.join(format!("{name}-{n}"));
                std::fs::create_dir_all(&home).unwrap();
                Device {
                    api: signed(url, &token(n), &d, &s),
                    token: token(n),
                    device: d,
                    signing: s,
                    name: n,
                    home,
                }
            })
            .collect();
        Who {
            chain,
            keys: UserKeys::new(newest.clone(), []).unwrap(),
            newest,
            user: key.user_id,
            name: name.into(),
            email: key.email,
            devices,
        }
    }

    pub(super) struct World {
        pub(super) _registry: gruntas_devregistry::Running,
        pub(super) url: String,
        pub(super) ws: String,
        pub(super) maya: Who,
        pub(super) dana: Who,
        pub(super) root: PathBuf,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Maya's workspace on `plan`, with Dana in it: both pin its list on
    /// every machine.
    pub(super) fn world(test: &str, plan: &str) -> World {
        world_with(test, plan, |_| {})
    }

    /// `world`, with `first` run once Maya's list starts, before Dana joins.
    pub(super) fn world_with(test: &str, plan: &str, first: impl FnOnce(&World)) -> World {
        let registry = gruntas_devregistry::start(
            TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let url = format!("{}/v1", registry.url());
        let root = std::env::temp_dir().join(format!("gruntas-pj09-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let maya = person(&url, &root, "maya", plan, &["desk", "laptop"]);
        let dana = person(&url, &root, "dana", plan, &["laptop", "rig"]);
        let ws = maya.devices[0].api.verify_key().unwrap().workspace;
        maya.devices[0].api.invite_member(&ws, &dana.email).unwrap();
        let w = World {
            _registry: registry,
            url,
            ws,
            maya,
            dana,
            root,
        };
        assert!(matches!(
            people::open(&w.maya.me(0), &w.ws, "owner", T).unwrap(),
            State::Pinned(_)
        ));
        first(&w);
        let member = w.maya.devices[0]
            .api
            .members(&w.ws)
            .unwrap()
            .into_iter()
            .find(|m| m.user_id == w.dana.user)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::scope(|s| {
            let admin = s.spawn(|| {
                people::invite(
                    &w.maya.me(0),
                    &w.ws,
                    &member,
                    |c| tx.send(c.to_string()).unwrap(),
                    &fast(),
                    T + 10,
                )
            });
            let code = PairingCode::parse(&rx.recv().unwrap()).unwrap();
            people::join(&w.dana.me(0), code, None, &fast()).unwrap();
            admin.join().unwrap().unwrap();
        });
        for (who, i) in [(&w.maya, 1), (&w.dana, 1)] {
            assert!(matches!(
                people::read(&who.me(i), &w.ws).unwrap(),
                State::Pinned(_)
            ));
        }
        w
    }

    /// An unfinished list (or a finished one) of `origin` with an open
    /// decision.
    pub(super) fn list(origin: &str, key: &str, state: &str) -> ListRecord {
        let at = "2026-12-04T08:00:00Z";
        serde_json::from_value(json!({
            "list": {"project": origin, "key": key, "title": format!("Ship {key}"), "state": state, "holder": {"session": "0190f3c2-0000-7000-8000-000000000001", "since": at}, "tasks": [], "createdAt": at, "updatedAt": at},
            "decisions": [{"id": "d-1", "key": "key-d-1", "project": origin, "list": key, "question": "Which cache?", "options": [{"id": "a", "label": "central"}, {"id": "b", "label": "per machine"}], "reversible": true, "openedBy": "0190f3c2-0000-7000-8000-0000000000aa", "openedAt": at, "state": "open"}],
        }))
        .unwrap()
    }

    /// `record` put in the person's own store through `personal`: its id.
    pub(super) fn put_personal(
        api: &Client,
        personal: &shared_lists::Shared,
        record: &ListRecord,
    ) -> gruntas_client::store::RecordId {
        put_personal_over(api, personal, record, 0)
    }

    /// `record` put in the person's own store over a tombstone at `gone`.
    pub(super) fn put_personal_over(
        api: &Client,
        personal: &shared_lists::Shared,
        record: &ListRecord,
        gone: u64,
    ) -> gruntas_client::store::RecordId {
        let ids = personal.ids();
        let id = ids.list(
            &ids.canonical_project(&record.list.project),
            &record.list.key,
        );
        let previous = (gone > 0).then_some(&[][..]);
        let sealed = store::seal(
            &store::Write {
                kind: StoreKind::List,
                id,
                version: gone + 1,
                previous,
                body: &serde_json::to_vec(record).unwrap(),
            },
            &personal.writer(),
        )
        .unwrap();
        api.put_state_record(&Put {
            id: &id.to_string(),
            kind: WireKind::List,
            version: gone + 1,
            replaces: gone,
            hint: Hint::NeedsYou,
            sealed: &sealed.bytes,
        })
        .unwrap();
        id
    }

    /// A session's status as its publisher writes it: a summary, a
    /// transcript-like history, a cost-bearing extension.
    pub(super) fn session(device: &Device, origin: &str, id: &str) -> SessionRecord {
        let now = "2026-12-04T09:00:00Z".to_owned();
        let mut task = Task {
            id: id.into(),
            status: TaskStatus {
                state: TaskState::Working,
                message: Some(Message::text("m-1", "migrating the cache")),
                timestamp: now.clone(),
            },
            history: vec![Message::text("m-0", "a private transcript line")],
            metadata: TaskMetadata::default(),
        };
        task.metadata.gruntas.project = Some(Field::harness(origin.to_owned()));
        task.metadata.gruntas.machine = Some(Field::harness(device.name.to_owned()));
        task.metadata.gruntas.branch = Some(Field::harness("cache".to_owned()));
        SessionRecord {
            device: device.device.id().to_string(),
            published_at: now,
            task,
        }
    }

    pub(super) fn project(w: &Workspace, origin: &str) -> share::Project {
        w.find(origin)
            .unwrap_or_else(|| panic!("{origin} is not shared"))
    }

    #[test]
    fn pj09_two_people_two_homes_an_admin_shares_and_the_member_sees_lists_decisions_status_lines_and_the_strip_and_no_transcript()
     {
        let w = world("sees", "");
        let Shared::Shared {
            project: id,
            readers,
        } = w.maya.share(&w.ws, 0, APP).unwrap()
        else {
            panic!("an admin's share is made, not asked")
        };
        assert_eq!(readers, 2);
        // Maya's laptop writes: a list with an open decision, its status
        // line (with a history the readers never get), and its day.
        let mw = w.maya.workspace(&w.ws, 1);
        let p = project(&mw, APP);
        assert_eq!(p.id, id);
        let ms = ProjectStore::open(&w.maya.me(1), &mw, &p);
        ms.put_list(&list(APP, "cache", "working")).unwrap();
        ms.put_status(&session(
            &w.maya.devices[1],
            APP,
            "0190f3c2-0000-7000-8000-000000000001",
        ))
        .unwrap();
        ms.put_activity(
            &id,
            "2026-12-04",
            "2026-12-04T09:00:00Z",
            Activity {
                sessions: 1,
                turns: 7,
                active_minutes: 42,
            },
        )
        .unwrap();
        // Both of Dana's homes read it all.
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            assert_eq!(
                dw.ring.len(),
                1,
                "Dana's {} holds the workspace key",
                w.dana.devices[i].name
            );
            let v = ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, APP))
                .view()
                .unwrap();
            assert!(v.refused.is_empty(), "{:?}", v.refused);
            let record = v.record.expect("the project's record");
            assert_eq!(
                (record.alias.as_str(), record.repos[0].origins[0].as_str()),
                ("app", APP)
            );
            assert_eq!(v.lists.len(), 1);
            assert_eq!(v.lists[0].record.list.key, "cache");
            assert_eq!(
                v.lists[0].record.decisions[0].question, "Which cache?",
                "the decision is read"
            );
            assert_eq!(v.status.len(), 1);
            let line = &v.status[0];
            assert_eq!(line.machine, "laptop");
            assert_eq!(
                line.record.task.status.message.as_ref().unwrap().summary(),
                "migrating the cache"
            );
            assert!(
                line.record.task.history.is_empty(),
                "no transcript reaches a reader"
            );
            assert_eq!(
                line.record
                    .task
                    .metadata
                    .gruntas
                    .branch
                    .as_ref()
                    .unwrap()
                    .value,
                "cache"
            );
            assert_eq!(v.activity.len(), 1);
            assert_eq!(
                v.activity[0].part.activity,
                Activity {
                    sessions: 1,
                    turns: 7,
                    active_minutes: 42
                }
            );
        }
        // Nothing but those kinds is in the project's store.
        let raw = ms.client().state_feed(0, Duration::ZERO).unwrap();
        assert!(
            raw.records.iter().all(|r| matches!(
                r.kind,
                WireKind::Project | WireKind::List | WireKind::Session | WireKind::Ledger
            )),
            "{:?}",
            raw.records.iter().map(|r| r.kind).collect::<Vec<_>>()
        );
        // The registry only ever holds the project's records sealed.
        assert!(raw.records.iter().all(|r| {
            !String::from_utf8_lossy(&r.sealed).contains("transcript")
                && !String::from_utf8_lossy(&r.sealed).contains("cache")
        }));
    }

    #[test]
    fn pj09_a_person_who_joins_after_the_share_is_wrapped_the_key_by_an_admins_machine() {
        let w = world_with("late", "", |w| {
            w.maya.share(&w.ws, 0, APP).unwrap();
        });
        assert!(
            w.dana.workspace(&w.ws, 0).ring.is_empty(),
            "nothing is wrapped to Dana yet"
        );
        // Maya's laptop's process opens its shared projects: it wraps the
        // key to whoever it hasn't, once.
        let mw = w.maya.workspace(&w.ws, 1);
        assert_eq!(
            share::wrap_missing(&w.maya.me(1), &mw).0,
            2,
            "Dana, and Maya's own list as the laptop sees it"
        );
        assert_eq!(share::wrap_missing(&w.maya.me(1), &mw).0, 0, "once");
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            assert_eq!(dw.ring.len(), 1);
            let v = ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, APP))
                .view()
                .unwrap();
            assert_eq!(v.record.unwrap().alias, "app");
        }
        // A member's machine wraps nothing.
        let dw = w.dana.workspace(&w.ws, 0);
        assert_eq!(share::wrap_missing(&w.dana.me(0), &dw).0, 0);
    }

    #[test]
    fn pj09_a_members_share_lands_as_a_request_an_admin_approves_in_one_step() {
        let w = world("request", "");
        let Shared::Requested { id } = w.dana.share(&w.ws, 0, APP).unwrap() else {
            panic!("a member's share is a request")
        };
        assert!(
            w.dana.workspace(&w.ws, 0).find(APP).is_none(),
            "nothing is shared yet"
        );
        let open = share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(
            (
                open[0].id.as_str(),
                open[0].target.origin.as_str(),
                open[0].target.alias.as_str()
            ),
            (id.as_str(), APP, "app")
        );
        // A request is sealed to the admins' machines: a member's does not
        // open it.
        assert!(
            share::requests(&w.dana.me(1), &w.dana.devices[1].device, &w.ws)
                .unwrap()
                .is_empty()
        );
        // One step: the admin's yes is the share.
        let (r, done) = share::approve(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            &w.ws,
            NAME,
            &id,
            T + 200,
        )
        .unwrap();
        assert_eq!(r.target.origin, APP);
        assert!(matches!(done, Shared::Shared { readers: 2, .. }));
        assert!(
            share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws)
                .unwrap()
                .is_empty(),
            "the request is answered"
        );
        let dw = w.dana.workspace(&w.ws, 1);
        let v = ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, APP))
            .view()
            .unwrap();
        assert_eq!(v.record.unwrap().alias, "app");
    }

    pub(super) fn by(who: &Who, i: usize) -> Signer {
        Signer {
            root: who.chain.root(),
            device_seq: who.chain.head().seq,
            device: who.devices[i].device.id(),
        }
    }

    /// The stand-in, playing a hostile registry, puts `e` at the end of
    /// the workspace's list unverified.
    pub(super) fn inject(url: &str, ws: &str, e: &SignedEntry) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let body = format!(
            r#"{{"bytes":"{}","signature":"{}"}}"#,
            hex(&e.bytes),
            hex(&e.signature)
        );
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/inject?ws={ws} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    pub(super) fn pinned(s: State) -> PeopleList {
        match s {
            State::Pinned(l) => l,
            other => panic!("not pinned: {other:?}"),
        }
    }

    #[test]
    fn pj09_a_second_share_of_one_origin_is_refused_already_shared_as_and_a_registry_injected_unsigned_share_is_refused()
     {
        let w = world("twice", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        // Again, from another machine and under another name: refused.
        let mut again = target(APP);
        again.alias = "app2".into();
        let refused = share::share(
            &w.maya.me(1),
            &w.maya.devices[1].device,
            &w.ws,
            NAME,
            &again,
            T + 300,
        )
        .unwrap_err();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            ("already_shared", "already shared as app")
        );
        let refused = w.dana.share(&w.ws, 0, APP).unwrap_err();
        assert_eq!(
            refused.message, "already shared as app",
            "a member's request is refused alike"
        );
        // The same origin spelt as a remote URL is the same origin.
        for spelt in [
            "https://github.com/acme/app.git",
            "git@github.com:acme/app.git",
            "GitHub.com/acme/app",
        ] {
            let refused = share::share(
                &w.maya.me(0),
                &w.maya.devices[0].device,
                &w.ws,
                NAME,
                &Target {
                    origin: spelt.into(),
                    ..target(APP)
                },
                T + 300,
            )
            .unwrap_err();
            assert_eq!(refused.code, "already_shared", "{spelt}");
        }
        // A project record a member writes is no name for the project.
        let dw = w.dana.workspace(&w.ws, 0);
        let dp = project(&dw, APP);
        let ds = ProjectStore::open(&w.dana.me(0), &dw, &dp);
        let mut forged = ds.view().unwrap().record.unwrap();
        forged.alias = "mine".into();
        ds.put_record(&forged).unwrap();
        let v = ProjectStore::open(&w.maya.me(0), &w.maya.workspace(&w.ws, 0), &dp)
            .view()
            .unwrap();
        assert!(
            v.record.is_none() && v.refused.len() == 1,
            "{:?}",
            v.refused
        );
        assert_eq!(w.maya.workspace(&w.ws, 0).projects().len(), 1);
        // The registry injects a share Dana's machine signed: no admin's.
        let dw = w.dana.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = Share {
            project: [0x5a; 32],
            generation: 1,
            keys: [7; WRAPPED_KEYS_LEN],
            tags: vec![dw.tag(WEB).unwrap()],
        };
        let e = l
            .next_entry(Change::Share(forged.clone()), by(&w.dana, 0), T + 400)
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        // The registry's own write path refuses it, as the clients do.
        assert_eq!(
            w.dana.devices[0]
                .api
                .append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])])
                .unwrap_err()
                .code(),
            "people_list_refused"
        );
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.maya, 1), (&w.dana, 0), (&w.dana, 1)] {
            let r = people::read(&who.me(i), &w.ws).unwrap_err();
            assert_eq!(r.code, "people_list_refused", "{r}");
            assert!(
                share::read(&who.me(i), &who.devices[i].device, &w.ws).is_err(),
                "no machine reads a share no admin signed"
            );
        }
    }

    #[test]
    fn pj09_a_share_claiming_an_admin_with_another_key_is_refused() {
        let w = world("claimed", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let dw = w.dana.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = Share {
            project: [0x5b; 32],
            generation: 1,
            keys: [7; WRAPPED_KEYS_LEN],
            tags: vec![dw.tag(WEB).unwrap()],
        };
        let e = l
            .next_entry(Change::Share(forged), by(&w.maya, 0), T + 400)
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.dana, 1)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused"
            );
        }
    }

    #[test]
    fn pj09_free_a_second_shared_project_is_refused_with_the_upgrade_line() {
        let w = world("free", "free");
        assert!(
            matches!(w.maya.share(&w.ws, 0, APP).unwrap(), Shared::Shared { .. }),
            "Free shares one"
        );
        let said = w.maya.devices[0].api.shared_projects(&w.ws).unwrap();
        assert_eq!((said.plan.as_str(), said.projects.len()), ("free", 1));
        let refused = w.maya.share(&w.ws, 1, WEB).unwrap_err();
        assert_eq!(refused.code, "upgrade");
        assert_eq!(refused.message, share::upgrade_line(NAME));
        assert_eq!(
            refused.message,
            "Acme is on Free, which shares one project. Share more on Pro: gruntas billing"
        );
        assert_eq!(
            w.maya.workspace(&w.ws, 0).projects().len(),
            1,
            "nothing more was signed"
        );
        // The registry holds the gate itself, for a client that skips it.
        let mw = w.maya.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.maya.me(0), &w.ws).unwrap());
        let second = Share {
            project: [0x5c; 32],
            generation: 1,
            keys: [7; WRAPPED_KEYS_LEN],
            tags: vec![mw.tag(WEB).unwrap()],
        };
        let e = l
            .next_entry(Change::Share(second), by(&w.maya, 0), T + 500)
            .sign(&w.maya.devices[0].signing)
            .unwrap();
        let refused = w.maya.devices[0]
            .api
            .append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])])
            .unwrap_err();
        assert_eq!(refused.code(), gruntas_api::projects::NEED_PRO);
        // A member's request on Free past its one is refused before it is
        // filed.
        assert_eq!(w.dana.share(&w.ws, 0, WEB).unwrap_err().code, "upgrade");
        assert!(
            share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pj09_the_notice_shows_once_per_machine_and_publish_off_keeps_that_machines_work_personal() {
        let w = world("notice", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let sid = "0190f3c2-0000-7000-8000-000000000002";
        // Dana's laptop publishes: the notice queues the first time only.
        let laptop = Scopes::open_at(
            &w.dana.opener(&w.url, &w.ws, 0),
            &w.dana.personal(&w.url, 0),
            T + 1000,
        );
        assert_eq!(laptop.scoped.len(), 1);
        laptop
            .mirror(&session(&w.dana.devices[0], APP, sid))
            .unwrap();
        let home = &w.dana.devices[0].home;
        assert_eq!(
            share::take_notices(home),
            vec![share::notice_line("app", NAME, 1)]
        );
        assert_eq!(
            share::take_notices(home),
            Vec::<String>::new(),
            "shown once"
        );
        laptop
            .mirror(&session(&w.dana.devices[0], APP, sid))
            .unwrap();
        assert!(
            share::take_notices(home).is_empty(),
            "never queued again on this machine"
        );
        assert_eq!(
            share::notice_line("app", NAME, 1),
            "app is shared with Acme: your agents' status here is visible to 1 person. Keep this machine's work private: gruntas project publish off"
        );
        // A session elsewhere is no project's.
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                WEB,
                "0190f3c2-0000-7000-8000-000000000009",
            ))
            .unwrap();
        // Dana's rig is another machine: `publish off` there, and its work
        // stays personal, with no notice.
        let id = w.dana.workspace(&w.ws, 1).find(APP).unwrap().hex();
        let rig_home = &w.dana.devices[1].home;
        let mut prefs = Prefs::load(rig_home);
        prefs.set_publishing(&id, false);
        prefs.save(rig_home).unwrap();
        // The laptop's running process sees `publish off` at once, and a
        // binding of the repository to another workspace (D24).
        assert!(laptop.find(APP).is_some());
        let mut prefs = Prefs::load(home);
        prefs.here.insert(APP.into(), "ws_elsewhere".into());
        prefs.save(home).unwrap();
        assert!(
            laptop.find(APP).is_none(),
            "bound to another workspace here"
        );
        prefs.here.clear();
        prefs.set_publishing(&id, false);
        prefs.save(home).unwrap();
        assert!(
            laptop.find(APP).is_none(),
            "publish off holds in a running process"
        );
        prefs.set_publishing(&id, true);
        prefs.save(home).unwrap();
        let rig = Scopes::open_at(
            &w.dana.opener(&w.url, &w.ws, 1),
            &w.dana.personal(&w.url, 1),
            T + 1000,
        );
        assert!(
            rig.scoped.is_empty() && rig.find(APP).is_none(),
            "the rig writes nothing to the project"
        );
        rig.mirror(&session(
            &w.dana.devices[1],
            APP,
            "0190f3c2-0000-7000-8000-000000000003",
        ))
        .unwrap();
        assert!(share::take_notices(rig_home).is_empty());
        let mw = w.maya.workspace(&w.ws, 0);
        let v = ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP))
            .view()
            .unwrap();
        let machines: Vec<_> = v
            .status
            .iter()
            .map(|s| (s.who.as_str(), s.machine.as_str()))
            .collect();
        assert_eq!(machines.len(), 1, "{machines:?}");
        assert_eq!(
            machines[0].1, "laptop",
            "the laptop's line alone: the rig's stayed personal"
        );
        assert!(
            share::take_notices(&w.maya.devices[0].home).is_empty(),
            "a machine that wrote nothing has no notice"
        );
    }

    #[test]
    fn pj09_list_ids_after_sharing_are_project_scoped_and_no_personal_copy_of_an_unfinished_list_remains()
     {
        let w = world("ids", "");
        let personal = w.maya.personal(&w.url, 0);
        let personal_id = put_personal(
            &w.maya.devices[0].api,
            &personal,
            &list(APP, "cache", "working"),
        );
        put_personal(
            &w.maya.devices[0].api,
            &personal,
            &list(APP, "done", "completed"),
        );
        put_personal(
            &w.maya.devices[0].api,
            &personal,
            &list(WEB, "other", "working"),
        );
        assert_eq!(personal.lists(None).unwrap().len(), 3);
        w.maya.share(&w.ws, 0, APP).unwrap();
        let mw = w.maya.workspace(&w.ws, 0);
        let p = project(&mw, APP);
        let store = ProjectStore::open(&w.maya.me(0), &mw, &p);
        assert_eq!(
            share::adopt(&mw, &p, &store, &personal).unwrap(),
            1,
            "the one unfinished list of the project moves"
        );
        assert_eq!(
            share::adopt(&mw, &p, &store, &personal).unwrap(),
            0,
            "and only once"
        );
        let left: Vec<_> = personal
            .lists(None)
            .unwrap()
            .into_iter()
            .map(|h| (h.record.list.project, h.record.list.key))
            .collect();
        assert!(
            !left.iter().any(|(_, k)| k == "cache"),
            "no personal copy of the unfinished list remains: {left:?}"
        );
        assert!(
            left.contains(&(APP.to_owned(), "done".to_owned()))
                && left.contains(&(WEB.to_owned(), "other".to_owned())),
            "finished and other projects' lists stay personal: {left:?}"
        );
        // The list's id is the project-scoped one, which Dana derives too.
        let scoped = store
            .ids()
            .list(&store.ids().canonical_project(APP), "cache");
        assert_ne!(scoped, personal_id);
        let dw = w.dana.workspace(&w.ws, 1);
        let ds = ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, APP));
        assert_eq!(
            ds.ids().list(&ds.ids().canonical_project(APP), "cache"),
            scoped
        );
        let v = ds.view().unwrap();
        assert_eq!(v.lists.len(), 1);
        assert_eq!(v.lists[0].record.list.key, "cache");
        let feed = ds.client().state_feed(0, Duration::ZERO).unwrap();
        assert!(
            feed.records
                .iter()
                .any(|r| r.kind == WireKind::List && r.id == scoped.to_string())
        );
        // Removed from the project (a tombstone), then made again while
        // this machine kept it personal: it moves again over the tombstone.
        let held = store
            .client()
            .state_feed(0, Duration::ZERO)
            .unwrap()
            .records
            .into_iter()
            .find(|r| r.id == scoped.to_string())
            .unwrap();
        store
            .client()
            .remove_state_record(&scoped.to_string(), held.version)
            .unwrap();
        let mine = personal.lists(None).unwrap().len();
        // The personal copy's tombstone: the version after the one removed.
        let gone = 2;
        let _ = personal_id;
        put_personal_over(
            &w.maya.devices[0].api,
            &personal,
            &list(APP, "cache", "working"),
            gone,
        );
        assert_eq!(personal.lists(None).unwrap().len(), mine + 1);
        assert_eq!(
            share::adopt(&mw, &p, &store, &personal).unwrap(),
            1,
            "moved over the tombstone"
        );
        assert_eq!(personal.lists(None).unwrap().len(), mine);
        // Dana's own list of that name stays personal: Maya's is never
        // written over.
        let dana_personal = w.dana.personal(&w.url, 1);
        put_personal(
            &w.dana.devices[1].api,
            &dana_personal,
            &list(APP, "cache", "working"),
        );
        assert_eq!(
            share::adopt(&dw, &project(&dw, APP), &ds, &dana_personal).unwrap(),
            0
        );
        assert_eq!(dana_personal.lists(None).unwrap().len(), 1);
        assert_eq!(ds.view().unwrap().lists[0].who, "maya");
        // The project-scoped list handle reads it under that id.
        let (keys, ids, chains) = ds.list_keys(&w.dana.chain);
        let lists = shared_lists::Shared::for_project(
            keys,
            w.dana.user.clone(),
            ids,
            w.dana.personal(&w.url, 1),
            chains,
        );
        let held = lists.lists(None).unwrap();
        assert_eq!(held.iter().map(|h| h.id).collect::<Vec<_>>(), vec![scoped]);
    }
}

/// PJ10 — Restrict a project to a cluster, and remove people from it. The
/// pj09 world on Business: Maya owns the workspace (desk, laptop), Dana is
/// a member (laptop, rig); APP is shared, and restricted to the named
/// cluster `design`.
mod pj10 {
    use super::pj09::*;
    use gruntas_api::Client;
    use gruntas_client::people_list::{Change, PeopleList};
    use gruntas_client::workspace_key;
    use gruntas_harness::daemon::lists::Store;
    use gruntas_harness::sync::people;
    use gruntas_harness::sync::project_share::{self as share, Left, ProjectStore, Scopes};
    use std::io::{Read as _, Write as _};

    const DAY: u64 = 24 * 60 * 60;

    /// `change`, signed by Maya's desk onto the list as it stands, at `at`.
    pub(super) fn admin(w: &World, change: Change, at: u64) -> PeopleList {
        let l = pinned(people::read(&w.maya.me(0), &w.ws).unwrap());
        let e = l
            .next_entry(change, by(&w.maya, 0), at)
            .sign(&w.maya.devices[0].signing)
            .unwrap();
        w.maya.devices[0]
            .api
            .append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])])
            .unwrap();
        pinned(people::read(&w.maya.me(0), &w.ws).unwrap())
    }

    /// Maya's desk, online: what an admin's machine does each time.
    pub(super) fn admin_online(w: &World, at: u64) -> share::Workspace {
        share::keep(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            w.maya.workspace(&w.ws, 0),
            at,
        )
    }

    /// A Business world with APP shared and restricted to `design`, whose
    /// people are Maya and, when `dana`, Dana.
    fn restricted(test: &str, dana: bool) -> World {
        let w = world(test, "business");
        w.maya.share(&w.ws, 0, APP).unwrap();
        admin(&w, Change::CreateCluster("design".into()), T + 110);
        admin(
            &w,
            Change::ClusterAdd("design".into(), w.maya.chain.root()),
            T + 111,
        );
        if dana {
            admin(
                &w,
                Change::ClusterAdd("design".into(), w.dana.chain.root()),
                T + 112,
            );
        }
        let readers = share::restrict(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            &w.ws,
            NAME,
            APP,
            "design",
            T + 120,
        )
        .unwrap();
        assert_eq!(readers, 1 + usize::from(dana));
        w
    }

    /// Machine `i` of `who`'s process opening its shared projects at `at`.
    pub(super) fn scopes(w: &World, who: &Who, i: usize, at: u64) -> Scopes {
        Scopes::open_at(&who.opener(&w.url, &w.ws, i), &who.personal(&w.url, i), at)
    }

    /// The stand-in, playing a hostile registry, serves the workspace's list
    /// cut to its first `keep` entries from now on.
    pub(super) fn withhold(url: &str, ws: &str, keep: u64) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/inject?ws={ws}&keep={keep} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    pub(super) fn lists_here(home: &std::path::Path) -> Vec<(String, String)> {
        Store::read(home, jiff::Timestamp::now())
            .unwrap()
            .lists()
            .iter()
            .map(|l| (l.project.clone(), l.key.clone()))
            .collect()
    }

    #[test]
    fn pj10_restricted_to_a_named_cluster_a_member_outside_sees_the_name_not_the_content_and_gets_the_hint()
     {
        let w = restricted("outside", false);
        // Maya's laptop writes under the key made for the cluster.
        let mw = w.maya.workspace(&w.ws, 1);
        let mp = project(&mw, APP);
        assert!(mp.reads && mp.current && mp.keys.generation() > 1, "{mp:?}");
        let ms = ProjectStore::open(&w.maya.me(1), &mw, &mp);
        ms.put_list(&list(APP, "cache", "working")).unwrap();
        ms.put_status(&session(
            &w.maya.devices[1],
            APP,
            "0190f3c2-0000-7000-8000-000000000001",
        ))
        .unwrap();
        assert_eq!(ms.view().unwrap().lists.len(), 1);
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            assert!(dw.projects().is_empty(), "Dana reads nothing");
            let closed = dw.closed();
            assert_eq!(closed.len(), 1);
            assert_eq!(closed[0].restricted.as_deref(), Some("design"));
            // The name, never the content.
            let v = ProjectStore::open(&w.dana.me(i), &dw, &closed[0])
                .view()
                .unwrap();
            assert_eq!(v.record.as_ref().map(|r| r.alias.as_str()), Some("app"));
            assert!(
                v.lists.is_empty() && v.status.is_empty() && v.activity.is_empty(),
                "{v:?}"
            );
            // Not by what the client chooses to show: the keys Dana holds
            // open none of it.
            let forced = share::Project {
                reads: true,
                ..closed[0].clone()
            };
            let v = ProjectStore::open(&w.dana.me(i), &dw, &forced)
                .view()
                .unwrap();
            assert!(v.lists.is_empty() && v.status.is_empty(), "{v:?}");
            assert_eq!(v.refused.len(), 2, "{:?}", v.refused);
        }
        // Dana works in the repo: never blocked, her work stays personal,
        // and she is told once.
        let laptop = scopes(&w, &w.dana, 0, T + 300);
        assert!(laptop.scoped.is_empty() && laptop.find(APP).is_none());
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-000000000002",
            ))
            .unwrap();
        let home = &w.dana.devices[0].home;
        assert_eq!(share::take_notices(home), vec!["Acme has a project for this repo, but you can't see it yet. Ask an admin to add you to the cluster design".to_owned()]);
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-000000000002",
            ))
            .unwrap();
        assert!(share::take_notices(home).is_empty(), "once");
        assert_eq!(
            share::hint_line(NAME, None),
            "Acme has a project for this repo, but you can't see it yet. Ask an admin"
        );
        let v = ms.view().unwrap();
        assert_eq!(v.status.len(), 1, "Dana's line was never published");
        // Below Business, restricting is refused with the upgrade line,
        // before anything is signed.
        let pro = world("outside-pro", "");
        pro.maya.share(&pro.ws, 0, APP).unwrap();
        let r = share::restrict(
            &pro.maya.me(0),
            &pro.maya.devices[0].device,
            &pro.ws,
            NAME,
            APP,
            "design",
            T + 200,
        )
        .unwrap_err();
        assert_eq!(
            (r.code, r.message.as_str()),
            (
                "upgrade",
                "Restricting a project to a cluster is on Business. Acme's projects stay open to everyone in it: gruntas billing"
            )
        );
        assert!(
            pro.maya
                .workspace(&pro.ws, 0)
                .find(APP)
                .unwrap()
                .restricted
                .is_none()
        );
    }

    #[test]
    fn pj10_removing_a_person_rotates_the_key_their_machines_stop_publishing_and_new_records_are_unreadable_to_them()
     {
        let w = restricted("removed", true);
        let laptop = scopes(&w, &w.dana, 0, T + 300);
        assert_eq!(laptop.scoped.len(), 1, "Dana reads it");
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-000000000002",
            ))
            .unwrap();
        // What Dana's laptop holds: a list of the project, and its keys.
        let home = &w.dana.devices[0].home;
        let held: gruntas_client::store::fold::ListRecord = list(APP, "cache", "working");
        Store::update(home, jiff::Timestamp::now(), |s| {
            s.adopt([&held], jiff::Timestamp::now());
            Ok(())
        })
        .unwrap()
        .unwrap();
        let kept = project(&w.dana.workspace(&w.ws, 0), APP);
        // Dana's own unfinished list in the project.
        ProjectStore::open(&w.dana.me(0), &w.dana.workspace(&w.ws, 0), &kept)
            .put_list(&list(APP, "hers", "working"))
            .unwrap();
        let mw = w.maya.workspace(&w.ws, 0);
        assert_eq!(
            ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP))
                .view()
                .unwrap()
                .status
                .len(),
            1
        );
        // An admin takes Dana out of the cluster; the admin's machine makes
        // the key again for those left.
        admin(
            &w,
            Change::ClusterRemove("design".into(), w.dana.chain.root()),
            T + 400,
        );
        let before = project(&w.maya.workspace(&w.ws, 0), APP);
        assert!(
            !before.current,
            "the old key is no longer one to write under"
        );
        let mw = admin_online(&w, T + 401);
        let after = project(&mw, APP);
        assert!(
            after.current && after.keys.generation() > kept.keys.generation(),
            "rotated: {kept:?} → {after:?}"
        );
        // Dana's machines stop publishing at once and drop what they hold.
        let laptop = scopes(&w, &w.dana, 0, T + 402);
        assert!(laptop.scoped.is_empty() && laptop.find(APP).is_none());
        assert!(
            !lists_here(home).iter().any(|(p, _)| p == APP),
            "dropped: {:?}",
            lists_here(home)
        );
        // Her own unfinished list went back to her: her work stays hers.
        let mine: Vec<_> = w
            .dana
            .personal(&w.url, 0)
            .lists(None)
            .unwrap()
            .into_iter()
            .map(|h| h.record.list.key)
            .collect();
        assert_eq!(mine, vec!["hers".to_owned()]);
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-000000000003",
            ))
            .unwrap();
        let rig = scopes(&w, &w.dana, 1, T + 402);
        assert!(rig.scoped.is_empty());
        // Maya writes after the rotation: unreadable with what Dana kept.
        let ms = ProjectStore::open(
            &w.maya.me(1),
            &w.maya.workspace(&w.ws, 1),
            &project(&w.maya.workspace(&w.ws, 1), APP),
        );
        ms.put_list(&list(APP, "after", "working")).unwrap();
        let v = ms.view().unwrap();
        assert_eq!(
            v.lists
                .iter()
                .map(|l| l.record.list.key.as_str())
                .collect::<Vec<_>>(),
            vec!["after"],
            "hers left the project"
        );
        assert!(
            v.status.is_empty(),
            "Dana's line is no longer taken: {:?}",
            v.status
        );
        let theirs = ProjectStore::open(&w.dana.me(0), &w.dana.workspace(&w.ws, 0), &kept)
            .view()
            .unwrap();
        assert!(theirs.lists.is_empty(), "{:?}", theirs.lists);
        assert!(
            theirs.refused.iter().any(|r| r.starts_with("list")),
            "{:?}",
            theirs.refused
        );
        // And what the registry holds is under the new generation alone.
        let raw = ms
            .client()
            .state_feed(0, std::time::Duration::ZERO)
            .unwrap();
        for r in raw
            .records
            .iter()
            .filter(|r| r.kind == gruntas_api::state::Kind::List)
        {
            assert_eq!(
                gruntas_client::e2e::person_generation(&r.sealed).unwrap(),
                after.keys.generation()
            );
        }
    }

    #[test]
    fn pj10_project_leave_stops_locally_at_once_and_the_admins_next_device_signs_the_removal() {
        let w = restricted("leave", true);
        let laptop = scopes(&w, &w.dana, 0, T + 300);
        assert!(laptop.find(APP).is_some());
        let home = &w.dana.devices[0].home;
        let held = list(APP, "cache", "working");
        Store::update(home, jiff::Timestamp::now(), |s| {
            s.adopt([&held], jiff::Timestamp::now());
            Ok(())
        })
        .unwrap()
        .unwrap();
        let left = share::leave(
            &w.dana.me(0),
            &w.dana.devices[0].device,
            &w.ws,
            APP,
            Some(home),
            None,
            T + 310,
        )
        .unwrap();
        assert_eq!(left, Left::Left { signed: false });
        // At once, in the running process too, and what it held is gone.
        assert!(laptop.find(APP).is_none(), "stopped at once");
        assert!(!lists_here(home).iter().any(|(p, _)| p == APP));
        assert!(scopes(&w, &w.dana, 0, T + 311).scoped.is_empty());
        // Nothing is signed yet; it isn't a share request either.
        let l = pinned(people::read(&w.maya.me(1), &w.ws).unwrap());
        let id = project(&w.maya.workspace(&w.ws, 1), APP).id;
        assert!(l.project(&id).unwrap().removed.is_empty());
        assert!(
            share::requests(&w.maya.me(1), &w.maya.devices[1].device, &w.ws)
                .unwrap()
                .is_empty()
        );
        let filed = w.maya.devices[1]
            .api
            .share_requests(&w.ws)
            .unwrap()
            .remove(0);
        // Maya's laptop is the next admin device online: it signs the
        // removal and makes the key again.
        let before = project(&w.maya.workspace(&w.ws, 1), APP).keys.generation();
        let mine = scopes(&w, &w.maya, 1, T + 320);
        assert_eq!(mine.scoped.len(), 1);
        let l = pinned(people::read(&w.maya.me(0), &w.ws).unwrap());
        assert_eq!(l.project(&id).unwrap().removed, vec![w.dana.chain.root()]);
        assert!(
            l.in_cluster(&w.dana.chain.root(), "design"),
            "still in the cluster, out of the project"
        );
        let after = project(&w.maya.workspace(&w.ws, 1), APP);
        assert!(after.current && after.keys.generation() > before);
        // Dana reads it no more anywhere, and her other machine stops too.
        let dw = w.dana.workspace(&w.ws, 1);
        assert!(dw.projects().is_empty() && dw.closed().len() == 1);
        assert!(scopes(&w, &w.dana, 1, T + 330).scoped.is_empty());
        // No hint for a project she left.
        let laptop = scopes(&w, &w.dana, 0, T + 330);
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-000000000004",
            ))
            .unwrap();
        assert!(share::take_notices(home).is_empty());
        // An admin lets her back (out of the cluster and in again); the
        // registry replays her old request: nothing is signed from it.
        admin(
            &w,
            Change::ClusterRemove("design".into(), w.dana.chain.root()),
            T + 340,
        );
        admin(
            &w,
            Change::ClusterAdd("design".into(), w.dana.chain.root()),
            T + 341,
        );
        admin_online(&w, T + 342);
        assert!(project(&w.dana.workspace(&w.ws, 1), APP).reads, "back in");
        w.dana.devices[0]
            .api
            .file_share_request(&w.ws, &filed.from, &filed.sealed)
            .unwrap();
        admin_online(&w, T + 343);
        let l = pinned(people::read(&w.maya.me(0), &w.ws).unwrap());
        assert!(
            l.project(&id).unwrap().removed.is_empty(),
            "a stale leave signs nothing"
        );
        assert!(
            w.maya.devices[0]
                .api
                .share_requests(&w.ws)
                .unwrap()
                .is_empty(),
            "and is ended"
        );
        // Leaving an open project is unfollowing it.
        let open = world("leave-open", "");
        open.maya.share(&open.ws, 0, WEB).unwrap();
        assert_eq!(
            share::leave(
                &open.dana.me(0),
                &open.dana.devices[0].device,
                &open.ws,
                WEB,
                None,
                None,
                T + 300
            )
            .unwrap(),
            Left::Unfollowed
        );
        let p = open.dana.workspace(&open.ws, 0).find(WEB).unwrap();
        assert!(!share::Prefs::load(&open.dana.devices[0].home).followed(&p.hex()) && p.reads);
    }

    /// A machine `n` added to Dana's device list by her first.
    fn add_machine(w: &mut World, n: &'static str) {
        use gruntas_client::device_chain::{Change as DeviceChange, Kind, Subject};
        use gruntas_client::e2e::{DeviceKey, SigningKey, hex};
        let (d, s) = (DeviceKey::generate(), SigningKey::generate());
        let first = &w.dana.devices[0];
        let subject = Subject {
            kind: Kind::Device,
            name: n.into(),
            os: "linux".into(),
            device: d.public(),
            signing: s.public(),
        };
        let (next, added) = w
            .dana
            .chain
            .batch(
                &w.dana.newest,
                vec![DeviceChange::Add(subject)],
                first.device.id(),
                &first.signing,
                T + 200,
            )
            .unwrap();
        let entries = added
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect();
        let post = gruntas_api::sync::ListPost {
            entries,
            links: Vec::new(),
            wraps: vec![(
                d.id().to_string(),
                hex(&added.newest.wrap_to(&d.public()).unwrap()),
            )],
            start_over: false,
        };
        first.api.append_device_list(&post).unwrap();
        let token = format!("{}#{n}", first.token.split_once('#').unwrap().0);
        let api = signed(&w.url, &token, &d, &s);
        api.claim_key_device().unwrap();
        let home = w.root.join(format!("dana-{n}"));
        std::fs::create_dir_all(&home).unwrap();
        (w.dana.chain, w.dana.newest) = (next, added.newest);
        w.dana.keys = gruntas_client::user_key::UserKeys::new(w.dana.newest.clone(), []).unwrap();
        w.dana.devices.push(Device {
            api,
            token,
            device: d,
            signing: s,
            name: n,
            home,
        });
    }

    /// Round 2: a machine a reader adds gets the key from an admin's alone,
    /// with none of theirs online; a leave an admin overtakes by letting
    /// them back holds that machine no longer.
    #[test]
    fn pj10_a_readers_new_machine_is_wrapped_the_key_and_a_leave_ends_when_an_admin_lets_them_back()
    {
        let mut w = restricted("readd", true);
        add_machine(&mut w, "phone");
        assert!(
            w.dana
                .workspace(&w.ws, 2)
                .find(APP)
                .is_none_or(|p| !p.current),
            "not wrapped to the phone yet"
        );
        admin_online(&w, T + 300);
        let p = project(&w.dana.workspace(&w.ws, 2), APP);
        assert!(p.reads && p.current && p.keys.generation() > 1, "{p:?}");
        // Dana leaves on her laptop; before any admin's machine signs it,
        // an admin takes her out of the cluster and adds her back.
        assert_eq!(
            share::leave(
                &w.dana.me(0),
                &w.dana.devices[0].device,
                &w.ws,
                APP,
                None,
                None,
                T + 310
            )
            .unwrap(),
            Left::Left { signed: false }
        );
        assert!(scopes(&w, &w.dana, 0, T + 311).scoped.is_empty());
        admin(
            &w,
            Change::ClusterRemove("design".into(), w.dana.chain.root()),
            T + 320,
        );
        admin(
            &w,
            Change::ClusterAdd("design".into(), w.dana.chain.root()),
            T + 321,
        );
        admin_online(&w, T + 322);
        let id = project(&w.maya.workspace(&w.ws, 0), APP).id;
        assert!(
            pinned(people::read(&w.maya.me(0), &w.ws).unwrap())
                .project(&id)
                .unwrap()
                .removed
                .is_empty(),
            "the overtaken leave signs nothing"
        );
        let laptop = scopes(&w, &w.dana, 0, T + 323);
        assert_eq!(
            laptop.scoped.len(),
            1,
            "let back: the laptop publishes again"
        );
        assert!(share::Prefs::load(&w.dana.devices[0].home).left.is_empty());
    }

    #[test]
    fn pj10_adding_a_non_reader_moves_their_unfinished_lists_for_that_repo_into_the_project() {
        let w = restricted("adopt", false);
        let personal = w.dana.personal(&w.url, 1);
        put_personal(
            &w.dana.devices[1].api,
            &personal,
            &list(APP, "cache", "working"),
        );
        put_personal(
            &w.dana.devices[1].api,
            &personal,
            &list(APP, "done", "completed"),
        );
        put_personal(
            &w.dana.devices[1].api,
            &personal,
            &list(WEB, "other", "working"),
        );
        assert!(scopes(&w, &w.dana, 1, T + 300).scoped.is_empty());
        assert_eq!(
            personal.lists(None).unwrap().len(),
            3,
            "a non-reader's work stays personal"
        );
        // An admin adds Dana to the cluster: the admin's machine wraps her
        // the project's key.
        admin(
            &w,
            Change::ClusterAdd("design".into(), w.dana.chain.root()),
            T + 400,
        );
        admin_online(&w, T + 401);
        let rig = scopes(&w, &w.dana, 1, T + 402);
        assert_eq!(rig.scoped.len(), 1, "Dana reads it now");
        let left: Vec<_> = personal
            .lists(None)
            .unwrap()
            .into_iter()
            .map(|h| (h.record.list.project, h.record.list.key))
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(
            left.contains(&(APP.to_owned(), "done".to_owned()))
                && left.contains(&(WEB.to_owned(), "other".to_owned())),
            "finished and other repos' lists stay personal: {left:?}"
        );
        let mw = w.maya.workspace(&w.ws, 0);
        let v = ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP))
            .view()
            .unwrap();
        let dana = mw.list.person(&w.dana.chain.root()).unwrap().name.clone();
        assert_eq!(
            v.lists
                .iter()
                .map(|l| (l.who.as_str(), l.record.list.key.as_str()))
                .collect::<Vec<_>>(),
            vec![(dana.as_str(), "cache")]
        );
    }

    #[test]
    fn pj10_a_withheld_removal_entry_is_bounded_by_the_staleness_rule_and_an_injected_unsigned_reader_is_refused()
     {
        let w = restricted("withheld", true);
        let head = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        assert_eq!(scopes(&w, &w.dana, 0, T + 300).scoped.len(), 1);
        // Maya takes Dana out; the registry withholds the entry from
        // everyone else from then on.
        admin(
            &w,
            Change::ClusterRemove("design".into(), w.dana.chain.root()),
            T + 400,
        );
        withhold(&w.url, &w.ws, head.head().seq + 1);
        // Dana's machine, not told, keeps publishing — while the list it
        // holds is fresh, and no longer: 7 days from its head bound it.
        assert_eq!(scopes(&w, &w.dana, 0, head.time() + DAY).scoped.len(), 1);
        assert!(
            scopes(&w, &w.dana, 0, head.time() + 7 * DAY + 1)
                .scoped
                .is_empty(),
            "stale: it publishes nothing"
        );
        // An admin's machine re-signs the head every 3 days, so a registry
        // that withholds the removal must withhold that too.
        let r = people::read(&w.maya.me(0), &w.ws).unwrap_err();
        assert_eq!(
            r.code, "people_list_refused",
            "the admin's own machine sees the rollback: {r}"
        );

        // A reader the registry makes up is refused: a cluster entry no
        // admin signed, and a key no admin's machine wrapped.
        let w = restricted("injected", false);
        let dw = w.dana.workspace(&w.ws, 0);
        let p = dw.closed().remove(0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = p.keys.at_share().rotate(l.head().seq);
        let to = [w.dana.devices[0].device.public()];
        // The registry seals a key of its own, naming Dana's rig as sender
        // (it can't sign as it).
        let registry = gruntas_client::e2e::SigningKey::generate();
        let sealed = workspace_key::seal_rotation(
            &forged,
            &w.ws,
            &p.id,
            l.head().seq,
            &w.dana.devices[1].device.id(),
            &registry,
            &to,
        )
        .unwrap();
        let rig: &Client = &w.dana.devices[1].api;
        rig.put_project_key(
            &w.ws,
            &p.hex(),
            forged.generation(),
            &w.dana.user,
            &w.dana.devices[1].device.id().to_string(),
            &sealed,
        )
        .unwrap();
        let dw = w.dana.workspace(&w.ws, 0);
        assert!(
            dw.rotations.is_empty() && dw.projects().is_empty(),
            "a key no admin's machine, nor her own, signed is not taken"
        );
        // Even one her own machine wraps her makes her no reader.
        let sealed = workspace_key::seal_rotation(
            &forged,
            &w.ws,
            &p.id,
            l.head().seq,
            &w.dana.devices[1].device.id(),
            &w.dana.devices[1].signing,
            &to,
        )
        .unwrap();
        rig.put_project_key(
            &w.ws,
            &p.hex(),
            forged.generation(),
            &w.dana.user,
            &w.dana.devices[1].device.id().to_string(),
            &sealed,
        )
        .unwrap();
        let dw = w.dana.workspace(&w.ws, 0);
        assert!(dw.projects().is_empty() && !dw.closed()[0].reads);
        // Nor one an admin's machine dated past the list's head, which a
        // later removal would then not rotate.
        let mw = w.maya.workspace(&w.ws, 0);
        let ahead = l.head().seq + 5;
        let future = project(&mw, APP).keys.at_share().rotate(ahead);
        let to: Vec<_> = w.maya.chain.devices().iter().map(|d| d.device).collect();
        let sealed = workspace_key::seal_rotation(
            &future,
            &w.ws,
            &p.id,
            ahead,
            &w.maya.devices[0].device.id(),
            &w.maya.devices[0].signing,
            &to,
        )
        .unwrap();
        w.maya.devices[0]
            .api
            .put_project_key(
                &w.ws,
                &p.hex(),
                future.generation(),
                &w.maya.user,
                &w.maya.devices[0].device.id().to_string(),
                &sealed,
            )
            .unwrap();
        let mp = project(&w.maya.workspace(&w.ws, 1), APP);
        assert!(
            mp.since <= l.head().seq && mp.keys.generation() != future.generation(),
            "{mp:?}"
        );
        let e = l
            .next_entry(
                Change::ClusterAdd("design".into(), w.dana.chain.root()),
                by(&w.dana, 0),
                T + 500,
            )
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.dana, 0), (&w.dana, 1)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused"
            );
            assert!(
                scopes(&w, who, i, T + 600).scoped.is_empty(),
                "no machine reads a list with an unsigned reader"
            );
        }
    }
}

/// PJ09b — The shared-rename prompt, answers on lists in a shared
/// project's store, and pins for its views. The pj09 world: Maya owns the
/// workspace (desk, laptop), Dana is a member (laptop, rig); APP is shared.
mod pj09b {
    use super::pj09::*;
    use gruntas_api::sync::ListPost;
    use gruntas_client::device_chain::{Change as DeviceChange, Kind, Subject};
    use gruntas_client::e2e::{DeviceKey, SigningKey, hex};
    use gruntas_client::lists::{Choice, DecisionState};
    use gruntas_client::protocol::OriginKind;
    use gruntas_client::store::fold::{Progress, Verdict};
    use gruntas_client::store::intent::IntentOrigin;
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::sync::answers::{self, Answering, Holder};
    use gruntas_harness::sync::people;
    use gruntas_harness::sync::project_share::{self as share, Prefs, ProjectStore, Scopes};
    use gruntas_harness::sync::shared_lists;
    use std::io::{Read as _, Write as _};
    use std::sync::Arc;

    /// The origin APP's repository is renamed to.
    const MOVED: &str = "github.com/acme/application";
    /// The session holding the lists `list` makes, on Maya's desk.
    const HOLDER: &str = "0190f3c2-0000-7000-8000-000000000001";

    fn scopes(w: &World, who: &Who, i: usize, at: u64) -> Scopes {
        Scopes::open_at(&who.opener(&w.url, &w.ws, i), &who.personal(&w.url, i), at)
    }

    /// The questions machine `i` of `who` has waiting.
    fn asks(who: &Who, i: usize) -> Vec<share::Rename> {
        Prefs::load(&who.devices[i].home).asks
    }

    /// The people list's head seq, as machine `i` of `who` reads it.
    fn head(w: &World, who: &Who, i: usize) -> u64 {
        pinned(people::read(&who.me(i), &w.ws).unwrap()).head().seq
    }

    /// Each of `who`'s machine `i` reads APP and MOVED as the one project
    /// `id`, its list `cache` kept under the same id, its record following
    /// MOVED.
    fn one_project(
        w: &World,
        who: &Who,
        i: usize,
        id: [u8; 32],
        list_id: gruntas_client::store::RecordId,
    ) {
        let ww = who.workspace(&w.ws, i);
        let (old, new) = (project(&ww, APP), project(&ww, MOVED));
        assert_eq!((old.id, new.id), (id, id), "one project, its id kept");
        let store = ProjectStore::open(&who.me(i), &ww, &new);
        let v = store.view().unwrap();
        assert!(v.refused.is_empty(), "{:?}", v.refused);
        assert_eq!(
            v.lists
                .iter()
                .map(|l| l.record.list.key.as_str())
                .collect::<Vec<_>>(),
            ["cache"],
            "its lists kept"
        );
        assert_eq!(
            v.record.unwrap().repos[0].origins,
            [MOVED, APP],
            "the record follows the new origin"
        );
        assert_eq!(
            store
                .ids()
                .list(&store.ids().canonical_project(APP), "cache"),
            list_id,
            "the list keeps its id"
        );
    }

    /// D8 for a shared project: the rename is asked once per machine,
    /// renamed meanwhile (the default a headless session takes, D33); an
    /// admin's yes signs the new origin's tag onto the people list, so every
    /// reader's work under it goes to the same project, with its id and lists.
    #[test]
    fn pj09b_renaming_a_shared_projects_remote_asks_once_per_machine_and_a_yes_signs_the_new_origin_keeping_id_and_lists()
     {
        let w = world("rename", "");
        let share::Shared::Shared { project: id, .. } = w.maya.share(&w.ws, 0, APP).unwrap() else {
            panic!("shared")
        };
        let mw = w.maya.workspace(&w.ws, 1);
        let list_id = ProjectStore::open(&w.maya.me(1), &mw, &project(&mw, APP))
            .put_list(&list(APP, "cache", "working"))
            .unwrap();
        // Maya's desk sees the repository's remote move: asked once.
        let desk = scopes(&w, &w.maya, 0, T + 1000);
        assert!(
            desk.find(MOVED).is_none(),
            "no share holds the new origin yet"
        );
        assert!(
            desk.renamed(APP, MOVED) && desk.renamed(APP, MOVED),
            "APP is a shared project's origin"
        );
        let r = asks(&w.maya, 0);
        assert_eq!(r.len(), 1, "once on this machine: {r:?}");
        let r = r[0].clone();
        assert_eq!(
            (
                r.alias.as_str(),
                r.was.as_str(),
                r.new.as_str(),
                r.project.as_str()
            ),
            ("app", APP, MOVED, hex(&id).as_str())
        );
        assert_eq!(
            share::rename_question(&r),
            "app's repo moved to github.com/acme/application (was github.com/acme/app). Is it the same project, renamed (keep lists and rules)? No makes it a different project"
        );
        assert_eq!(
            share::rename_pending_line(&r),
            "app's repo moved to github.com/acme/application (was github.com/acme/app): kept as app for now. Renamed, or a different project? You're asked at your next gruntas command in a terminal"
        );
        // Unanswered, the default holds: renamed.
        assert_eq!(desk.find(MOVED).expect("renamed meanwhile").project.id, id);
        // Every other machine is asked on its own, once: Maya's laptop, and
        // Dana's (a member's) laptop.
        for (who, i) in [(&w.maya, 1), (&w.dana, 0)] {
            let s = scopes(&w, who, i, T + 1000);
            assert!(s.renamed(APP, MOVED) && s.renamed(APP, MOVED));
            assert_eq!(asks(who, i), vec![r.clone()]);
        }
        assert!(
            w.dana.workspace(&w.ws, 1).find(MOVED).is_none(),
            "nothing signed yet: Dana's rig knows no rename"
        );
        // A member's yes keeps it on that machine and signs nothing.
        let at = head(&w, &w.maya, 0);
        assert!(
            !share::answer_rename(
                &w.dana.me(0),
                &w.dana.devices[0].device,
                &w.ws,
                &r,
                true,
                None,
                T + 1050
            )
            .unwrap()
        );
        assert_eq!(head(&w, &w.dana, 0), at);
        assert!(
            asks(&w.dana, 0).is_empty() && scopes(&w, &w.dana, 0, T + 1060).find(MOVED).is_some()
        );

        // The admin says yes: one signed people-list entry adds the tag.
        assert!(
            share::answer_rename(
                &w.maya.me(0),
                &w.maya.devices[0].device,
                &w.ws,
                &r,
                true,
                None,
                T + 1100
            )
            .unwrap()
        );
        assert!(
            asks(&w.maya, 0).is_empty()
                && !Prefs::load(&w.maya.devices[0].home)
                    .renamed
                    .contains_key(MOVED),
            "answered; the list holds it now"
        );
        for (who, i) in [(&w.maya, 1), (&w.dana, 0), (&w.dana, 1)] {
            assert_eq!(head(&w, who, i), at + 1, "one entry");
            one_project(&w, who, i, id, list_id);
        }
        assert_eq!(
            scopes(&w, &w.dana, 1, T + 1200)
                .find(MOVED)
                .expect("Dana's rig writes MOVED's work to it")
                .project
                .id,
            id
        );
        // Asked again on no machine; the laptop's question, answered there
        // after the list holds it, signs nothing more.
        assert!(desk.renamed(APP, MOVED) && asks(&w.maya, 0).is_empty());
        assert!(
            share::answer_rename(
                &w.maya.me(1),
                &w.maya.devices[1].device,
                &w.ws,
                &r,
                true,
                None,
                T + 1200
            )
            .unwrap()
        );
        assert_eq!(head(&w, &w.maya, 1), at + 1);
    }

    /// "A different project": nothing is signed, this machine stops writing
    /// the new origin's work to the project, and what it wrote there under
    /// it goes back — its status lines withdrawn, the lists moved back to
    /// the person's own store. An origin added by a member's machine is
    /// refused by every reader.
    #[test]
    fn pj09b_a_rename_answered_a_different_project_signs_nothing_and_takes_back_what_went_to_the_project()
     {
        let w = world("different", "");
        let share::Shared::Shared { project: id, .. } = w.maya.share(&w.ws, 0, APP).unwrap() else {
            panic!("shared")
        };
        let desk = scopes(&w, &w.maya, 0, T + 1000);
        assert!(desk.renamed(APP, MOVED));
        let r = asks(&w.maya, 0).pop().unwrap();
        // Meanwhile (renamed, the default), MOVED's work went to the project.
        let s = desk.find(MOVED).unwrap();
        desk.mirror(&session(
            &w.maya.devices[0],
            MOVED,
            "0190f3c2-0000-7000-8000-000000000002",
        ))
        .unwrap();
        s.store.put_list(&list(MOVED, "fork", "working")).unwrap();
        let view = || s.store.view().unwrap();
        assert_eq!((view().status.len(), view().lists.len()), (1, 1));
        let at = head(&w, &w.maya, 0);
        let personal = w.maya.personal(&w.url, 0);
        assert!(
            !share::answer_rename(
                &w.maya.me(0),
                &w.maya.devices[0].device,
                &w.ws,
                &r,
                false,
                Some(&personal),
                T + 1100
            )
            .unwrap()
        );
        assert_eq!(head(&w, &w.maya, 0), at, "nothing signed");
        assert!(desk.find(MOVED).is_none(), "a project of its own");
        assert!(asks(&w.maya, 0).is_empty());
        assert_eq!(
            (view().status.len(), view().lists.len()),
            (0, 0),
            "taken back from the project"
        );
        assert_eq!(
            personal
                .lists(None)
                .unwrap()
                .iter()
                .map(|h| (h.record.list.project.as_str(), h.record.list.key.as_str()))
                .collect::<Vec<_>>(),
            [(MOVED, "fork")]
        );
        // Renamed on from an unanswered rename: still the project's question.
        let laptop = scopes(&w, &w.maya, 1, T + 1200);
        assert!(
            laptop.renamed(APP, MOVED) && laptop.renamed(MOVED, "github.com/acme/renamed-again")
        );
        let waiting = asks(&w.maya, 1);
        assert_eq!(
            waiting
                .iter()
                .map(|a| (a.was.as_str(), a.new.as_str()))
                .collect::<Vec<_>>(),
            [(APP, "github.com/acme/renamed-again")],
            "the moot question goes"
        );
        assert_eq!(
            laptop
                .find("github.com/acme/renamed-again")
                .unwrap()
                .project
                .id,
            id
        );
        // Back to MOVED: asked again. A no unmaps every origin on the way.
        assert!(laptop.renamed("github.com/acme/renamed-again", MOVED));
        let back = asks(&w.maya, 1);
        assert_eq!(
            back.iter()
                .map(|a| (a.was.as_str(), a.new.as_str()))
                .collect::<Vec<_>>(),
            [(APP, MOVED)],
            "asked again: {back:?}"
        );
        let lp = w.maya.personal(&w.url, 1);
        assert!(
            !share::answer_rename(
                &w.maya.me(1),
                &w.maya.devices[1].device,
                &w.ws,
                &back[0],
                false,
                Some(&lp),
                T + 1300
            )
            .unwrap()
        );
        assert!(
            Prefs::load(&w.maya.devices[1].home).renamed.is_empty() && asks(&w.maya, 1).is_empty()
        );
        assert!(
            laptop.find(MOVED).is_none() && laptop.find("github.com/acme/renamed-again").is_none(),
            "neither is the project's"
        );
        // Two checkouts renamed apart: a no to one leaves the other. Back to
        // APP: the origin on the way is the project's no longer.
        let rig = scopes(&w, &w.dana, 1, T + 1300);
        let other = "github.com/acme/app-two";
        assert!(rig.renamed(APP, MOVED) && rig.renamed(APP, other));
        let two = asks(&w.dana, 1);
        assert_eq!(two.len(), 2, "{two:?}");
        let dp = w.dana.personal(&w.url, 1);
        assert!(
            !share::answer_rename(
                &w.dana.me(1),
                &w.dana.devices[1].device,
                &w.ws,
                &two[0],
                false,
                Some(&dp),
                T + 1350
            )
            .unwrap()
        );
        assert!(
            rig.find(MOVED).is_none() && rig.find(other).is_some(),
            "the other rename is still its own question"
        );
        assert!(
            rig.renamed(other, APP) && rig.find(other).is_none() && asks(&w.dana, 1).is_empty(),
            "back to APP: nothing left mapped or asked"
        );
        // An entry adding an origin, signed by a member's machine, is refused.
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let tag = w
            .dana
            .workspace(&w.ws, 0)
            .tag("github.com/acme/elsewhere")
            .unwrap();
        let e = l
            .next_entry(
                gruntas_client::people_list::Change::AddOrigin(id, tag),
                by(&w.dana, 0),
                T + 1400,
            )
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.dana, 1)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused"
            );
        }
    }

    /// Maya's phone: a browser on her device list, holding the workspace
    /// key, its approval key pinned on her desk.
    fn add_phone(w: &mut World) -> SigningKey {
        let (key, signing) = (DeviceKey::generate(), SigningKey::generate());
        let subject = Subject {
            kind: Kind::Browser,
            name: "phone".into(),
            os: "ios".into(),
            device: key.public(),
            signing: signing.public(),
        };
        let (chain, added) = w
            .maya
            .chain
            .batch(
                &w.maya.newest,
                vec![DeviceChange::Add(subject)],
                w.maya.devices[0].device.id(),
                &w.maya.devices[0].signing,
                T + 20,
            )
            .unwrap();
        let entries = added
            .entries
            .iter()
            .map(|e| (hex(&e.bytes), hex(&e.signatures_bytes())))
            .collect();
        let post = ListPost {
            entries,
            links: Vec::new(),
            wraps: vec![(
                key.id().to_string(),
                hex(&added.newest.wrap_to(&key.public()).unwrap()),
            )],
            start_over: false,
        };
        w.maya.devices[0].api.append_device_list(&post).unwrap();
        let token = w.maya.devices[0].token.replace("#desk", "#phone");
        let api = signed(&w.url, &token, &key, &signing);
        api.claim_key_device().unwrap();
        let home = w.root.join("maya-phone");
        std::fs::create_dir_all(&home).unwrap();
        w.maya.devices.push(Device {
            api,
            device: key,
            signing,
            token,
            name: "phone",
            home,
        });
        (w.maya.chain, w.maya.newest) = (chain, added.newest.clone());
        w.maya.keys = UserKeys::new(added.newest, []).unwrap();
        assert!(matches!(
            people::read(&w.maya.me(2), &w.ws).unwrap(),
            people::State::Pinned(_)
        ));
        let approval = SigningKey::generate();
        let pin = serde_json::json!({ "device": w.maya.devices[2].device.id().to_string(), "fingerprint": gruntas_client::approval::fingerprint(&approval.public().0) });
        let config = serde_json::json!({ "decide": "attended", "steer": "attended", gruntas_client::approval::PINS_KEY: [pin] });
        let gh = w.maya.devices[0].home.join("gh");
        std::fs::create_dir_all(gh.join("sessions")).unwrap();
        std::fs::write(gh.join(gruntas_api::home::CONFIG), config.to_string()).unwrap();
        approval
    }

    /// Machine `i` of Maya's: its handle on her own lists, and on its
    /// shared projects'.
    fn handles(w: &World, i: usize) -> (Arc<shared_lists::Shared>, Vec<Arc<shared_lists::Shared>>) {
        let personal = w.maya.personal(&w.url, i);
        let s = Scopes::open_at(&w.maya.opener(&w.url, &w.ws, i), &personal, T + 1000);
        (personal, s.scoped.iter().map(|s| s.lists.clone()).collect())
    }

    /// D27, D28: a list moved into a shared project's store keeps its
    /// answers the holder's — an answer from Maya's phone is ruled on by
    /// her desk, which holds the list, and judged by it alone.
    #[test]
    fn pj09b_an_answer_from_mayas_phone_to_a_decision_on_a_list_in_the_projects_store_is_ruled_on_by_the_holders_machine_alone()
     {
        let mut w = world("answers", "");
        let approval = add_phone(&mut w);
        w.maya.share(&w.ws, 0, APP).unwrap();
        let (desk, desk_projects) = handles(&w, 0);
        assert_eq!(desk_projects.len(), 1);
        // The desk holds the list, in the project's store.
        let mw = w.maya.workspace(&w.ws, 0);
        ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP))
            .put_list(&list(APP, "cache", "working"))
            .unwrap();
        assert!(
            desk.lists(None).unwrap().is_empty(),
            "not in Maya's own store"
        );

        // The phone answers, approved: the intent goes to Maya's store.
        let (phone, phone_projects) = handles(&w, 2);
        let origin = IntentOrigin {
            kind: OriginKind::Person,
            session: None,
            attended: true,
            via: Some("inbox".into()),
            role: None,
            ancestry: Vec::new(),
        };
        let a = Answering {
            decision: "d-1".into(),
            choice: Choice::Option("a".into()),
            origin,
            verified: true,
        };
        assert!(
            answers::send(&phone, &a, Some(&approval), jiff::Timestamp::now())
                .unwrap()
                .is_err(),
            "without the project's store the decision isn't found"
        );
        let sent = answers::send_in(
            &phone,
            &phone_projects,
            &a,
            Some(&approval),
            jiff::Timestamp::now(),
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(sent.progress, Progress::Sent | Progress::Queued),
            "{:?}",
            sent.progress
        );

        // The laptop, which doesn't hold it, neither rules nor judges.
        let (laptop, laptop_projects) = handles(&w, 1);
        let laptop_sessions = w.maya.devices[1].home.join("gh/sessions");
        std::fs::create_dir_all(&laptop_sessions).unwrap();
        let never = |_: &str| false;
        let held_by_laptop = Holder {
            dir: &w.maya.devices[1].home,
            sessions: &laptop_sessions,
            here: &never,
            hosted: &never,
        };
        assert!(
            answers::rule_in(
                &held_by_laptop,
                &laptop,
                &laptop_projects,
                jiff::Timestamp::now()
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            !shared_lists::judges_with(
                &laptop,
                |_: &str| laptop_projects.first().cloned(),
                &w.maya.devices[1].home,
                "d-1",
                never,
                never,
                jiff::Timestamp::now()
            ),
            "the laptop judges no answer to the desk's list"
        );
        let v = ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP))
            .view()
            .unwrap();
        assert!(
            v.lists[0].record.rulings.is_empty()
                && v.lists[0].record.decisions[0].state == DecisionState::Open,
            "nothing ruled from the laptop"
        );

        // The desk, the holder's machine: it judges, rules and applies.
        let sessions = w.maya.devices[0].home.join("gh/sessions");
        let hosted = |s: &str| s == HOLDER;
        let held_by_desk = Holder {
            dir: &w.maya.devices[0].home,
            sessions: &sessions,
            here: &hosted,
            hosted: &hosted,
        };
        assert_eq!(
            answers::rule_in(&held_by_desk, &desk, &desk_projects, jiff::Timestamp::now()).unwrap(),
            ["d-1"]
        );
        assert!(
            shared_lists::judges_with(
                &desk,
                |_: &str| desk_projects.first().cloned(),
                &w.maya.devices[0].home,
                "d-1",
                never,
                hosted,
                jiff::Timestamp::now()
            ),
            "the desk judges through the project's store"
        );
        // Every reader sees it applied, ruled by the desk alone.
        let dw = w.dana.workspace(&w.ws, 1);
        let v = ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, APP))
            .view()
            .unwrap();
        let l = &v.lists[0].record;
        assert_eq!(
            l.decisions[0].state,
            DecisionState::Answered,
            "put into the decision for the holder session"
        );
        assert_eq!(
            l.decisions[0].answer.as_ref().unwrap().choice,
            Choice::Option("a".into())
        );
        let desk_id = w.maya.devices[0].device.id().to_string();
        assert!(
            !l.rulings.is_empty() && l.rulings.iter().all(|r| r.by == desk_id),
            "{:?}",
            l.rulings
        );
        assert!(
            l.rulings
                .iter()
                .any(|r| r.verdict == Verdict::Applied && r.answer == sent.answer)
        );
        let st = answers::status_in(
            &phone,
            &phone_projects,
            &sent.answer,
            jiff::Timestamp::now(),
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(st.progress, Progress::Accepted { applied: true, .. }),
            "{:?}",
            st.progress
        );
        assert_eq!(st.line(), "Accepted by desk");
    }

    /// The stand-in told to misbehave (`POST /_state_store/hostile`).
    fn hostile(url: &str, act: &str) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_state_store/hostile?act={act} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    /// A status line the registry rolls back in the project's store is
    /// refused by a reader that saw the newer one; a reader that never did
    /// can't tell (it has no pin).
    #[test]
    fn pj09b_a_status_line_the_registry_rolls_back_in_the_projects_store_is_refused_by_a_reader_that_saw_the_newer_one()
     {
        let w = world("pins", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        hostile(&w.url, "record");
        let mw = w.maya.workspace(&w.ws, 1);
        let ms = ProjectStore::open(&w.maya.me(1), &mw, &project(&mw, APP));
        let mut line = session(&w.maya.devices[1], APP, HOLDER);
        ms.put_status(&line).unwrap();
        line.task.status.message = Some(gruntas_client::status::Message::text(
            "m-2",
            "the cache is migrated",
        ));
        ms.put_status(&line).unwrap();
        let summary = |v: &share::View| {
            v.status
                .iter()
                .map(|s| {
                    s.record
                        .task
                        .status
                        .message
                        .as_ref()
                        .unwrap()
                        .summary()
                        .to_owned()
                })
                .collect::<Vec<_>>()
        };
        let dw = w.dana.workspace(&w.ws, 0);
        let dp = project(&dw, APP);
        assert_eq!(
            summary(&ProjectStore::open(&w.dana.me(0), &dw, &dp).view().unwrap()),
            ["the cache is migrated"]
        );
        // The registry serves the first version again.
        hostile(
            &w.url,
            &format!("serve&id={}&index=0", ms.ids().session(HOLDER)),
        );
        let v = ProjectStore::open(&w.dana.me(0), &dw, &dp).view().unwrap();
        assert!(
            v.status.is_empty(),
            "the older line is never shown: {:?}",
            summary(&v)
        );
        assert!(
            v.refused.len() == 1 && v.refused[0].starts_with("session record"),
            "{:?}",
            v.refused
        );
        // Kept across processes: a new handle on this machine refuses it too.
        assert_eq!(
            ProjectStore::open(&w.dana.me(0), &w.dana.workspace(&w.ws, 0), &dp)
                .view()
                .unwrap()
                .refused
                .len(),
            1
        );
        // Dana's rig never read the newer one: it has nothing to hold it to.
        let rw = w.dana.workspace(&w.ws, 1);
        assert_eq!(
            summary(
                &ProjectStore::open(&w.dana.me(1), &rw, &project(&rw, APP))
                    .view()
                    .unwrap()
            ),
            ["migrating the cache"]
        );
    }
}

/// PJ11 — Prove projects end to end against a hostile registry. The
/// slices together on one stand-in, with each ticket's own helpers: the
/// pj09 world (Maya owns the workspace, her desk and laptop; Dana is a
/// member, her laptop and rig), each home with a daemon directory for its
/// Project records (pj03's scratch repositories and resolver) and, for the
/// ledger, a status publisher of its own (as pj06's).
mod pj11 {
    use super::pj03::{Scratch, list as filed};
    use super::pj06::{Days, TODAY, day};
    use super::pj09::*;
    use super::pj10::{admin, admin_online, lists_here, scopes, withhold};
    use gruntas_client::people_list::{Change, Share, WRAPPED_KEYS_LEN};
    use gruntas_client::project::Resolution;
    use gruntas_client::status::Board;
    use gruntas_client::store::id_key::ProjectId;
    use gruntas_client::store::ledger::{Activity, LedgerProject, LedgerRecord};
    use gruntas_client::user_key::UserKeys;
    use gruntas_harness::daemon::lists::Store;
    use gruntas_harness::sync::announce::Announcer;
    use gruntas_harness::sync::ledger;
    use gruntas_harness::sync::people;
    use gruntas_harness::sync::project_share::{self as share, Prefs, ProjectStore, Target};
    use gruntas_harness::sync::project_views::{self as views, Seen};
    use gruntas_harness::sync::projects;
    use gruntas_harness::sync::status_store::{self, Publisher, Reading};
    use std::io::{Read as _, Write as _};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const NOTES: &str = "github.com/acme/notes";
    const NOTEBOOK: &str = "github.com/acme/notebook";
    const MOVED: &str = "github.com/acme/application";
    const YESTERDAY: &str = "2026-12-11";

    /// One machine's status publisher writing its ledger from `days`.
    struct Ledger {
        a: Announcer,
        publisher: Publisher,
        days: Days,
        at: Instant,
    }

    impl Ledger {
        fn of(w: &World, who: &Who, i: usize) -> Ledger {
            let d = &who.devices[i];
            let days = Days::default();
            let a = Announcer {
                api: Arc::new(signed(&w.url, &d.token, &d.device, &d.signing)),
                keys: UserKeys::new(who.newest.clone(), []).unwrap(),
                chain: who.chain.clone(),
                device: d.device.id(),
            };
            Ledger {
                a,
                publisher: Publisher::signed_by(&d.signing).with_ledger(Box::new(days.clone())),
                days,
                at: Instant::now(),
            }
        }

        /// One tick, the ledger due, with `turns` in `origin` today.
        fn publish(&mut self, origin: &str, turns: u32) {
            self.days
                .set(TODAY, vec![day(Some(origin), TODAY, turns, turns * 10)]);
            self.at += ledger::EVERY + Duration::from_secs(1);
            let b = Board {
                device: self.a.device.to_string(),
                published_at: jiff::Timestamp::now().to_string(),
                sessions: Vec::new(),
                tasks: Vec::new(),
                load_history: Vec::new(),
            };
            self.publisher.publish(&b, &self.a, self.at).unwrap();
        }

        /// Every machine's records as this one reads them, through `cache`.
        fn read(&self, cache: &Path) -> Reading {
            std::fs::create_dir_all(cache).unwrap();
            let r = status_store::Reader {
                api: &self.a.api,
                keys: &self.a.keys,
                chain: &self.a.chain,
                cache: Some(&cache.join(status_store::CACHE_FILE)),
            };
            status_store::read(&r).unwrap()
        }
    }

    /// `d` as the ledger writer recorded it, at `at`.
    fn rec(d: &ledger::Day, at: &str) -> LedgerRecord {
        LedgerRecord {
            device: String::new(),
            project: LedgerProject::Unattributed,
            day: d.day.clone(),
            written_at: at.into(),
            activity: d.activity,
            cost: Vec::new(),
        }
    }

    /// The stand-in told to misbehave with the central store's records
    /// (`POST /_state_store/hostile`).
    fn hostile(url: &str, act: &str) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_state_store/hostile?act={act} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    fn origin_of(r: &Resolution) -> (&str, &str, &str) {
        match r {
            Resolution::Project(p) => (p.origin.as_str(), p.id_origin.as_str(), p.alias.as_str()),
            other => panic!("not a project: {other:?}"),
        }
    }

    /// Every list key `v` shows, sorted.
    fn keys(v: &share::View) -> Vec<String> {
        let mut k: Vec<String> = v.lists.iter().map(|l| l.record.list.key.clone()).collect();
        k.sort();
        k
    }

    /// Maya's laptop's view of app's store.
    fn maya_view(w: &World) -> share::View {
        let mw = w.maya.workspace(&w.ws, 1);
        ProjectStore::open(&w.maya.me(1), &mw, &project(&mw, APP))
            .view()
            .unwrap()
    }

    /// A personal project across two machines, and add-repo: Maya works in
    /// app and in web on her desk, and joins web to app; her laptop, a
    /// clone of app, sees the project whole — its record (web part of it),
    /// both lists, both machines' days summed, each as last reported.
    fn personal_project_across_two_machines_with_add_repo(w: &World, s: &Scratch) {
        let res = s.resolver();
        let (maya_desk, maya_laptop) = (w.maya.personal(&w.url, 0), w.maya.personal(&w.url, 1));
        let (md, ml) = (s.daemon("maya-desk"), s.daemon("maya-laptop"));
        let app = s.repo("maya/app", "git@github.com:acme/app.git");
        let web = s.repo("maya/web", "https://github.com/Acme/Web.git");
        let here = projects::reconcile(&md, Some(&*maya_desk), s.resolve(&app));
        assert_eq!(origin_of(&here), (APP, APP, "app"));
        assert_eq!(filed(&md, Some(&*maya_desk), APP, "cache"), APP);
        projects::reconcile(&md, Some(&*maya_desk), s.resolve(&web));
        assert_eq!(filed(&md, Some(&*maya_desk), WEB, "docs"), WEB);
        let ids = [
            maya_desk.list(APP, "cache").unwrap().unwrap().id,
            maya_desk.list(WEB, "docs").unwrap().unwrap().id,
        ];
        let catalog = projects::catalog(&md, Some(&*maya_desk), &res, vec![APP.into(), WEB.into()]);
        let joined = projects::add_repo(
            &md,
            Some(&*maya_desk),
            catalog.of(APP).unwrap(),
            &catalog,
            WEB,
        )
        .unwrap();
        assert_eq!(
            joined.repos.iter().map(|r| r.current()).collect::<Vec<_>>(),
            [APP, WEB]
        );
        assert_eq!(
            [
                maya_desk.list(APP, "cache").unwrap().unwrap().id,
                maya_desk.list(WEB, "docs").unwrap().unwrap().id
            ],
            ids,
            "nothing re-keyed"
        );
        // Each machine's day in the ledger.
        let (mut desk_ledger, mut laptop_ledger) =
            (Ledger::of(w, &w.maya, 0), Ledger::of(w, &w.maya, 1));
        desk_ledger.publish(APP, 3);
        laptop_ledger.publish(APP, 2);
        let clone = s.repo("maya-laptop/app", "https://github.com/acme/app");
        assert_eq!(
            origin_of(&projects::reconcile(
                &ml,
                Some(&*maya_laptop),
                s.resolve(&clone)
            )),
            (APP, APP, "app")
        );
        let catalog = projects::catalog(&ml, Some(&*maya_laptop), &res, Vec::new());
        assert_eq!(
            catalog.name("web", None).unwrap().alias,
            "app",
            "web names the project it is part of"
        );
        let reading = laptop_ledger.read(&w.root.join("maya-laptop-cache"));
        let now = jiff::Timestamp::now();
        let names = [(&w.maya.devices[0], "desk"), (&w.maya.devices[1], "laptop")]
            .into_iter()
            .map(|(d, n)| {
                (
                    d.device.id().to_string().to_ascii_lowercase(),
                    n.to_string(),
                )
            })
            .collect();
        let seen = Seen {
            projects: catalog.projects.clone(),
            records: projects::standing(projects::kept(&ml))
                .into_iter()
                .map(|k| k.record)
                .collect(),
            lists: maya_laptop
                .lists(None)
                .unwrap()
                .into_iter()
                .map(|h| h.record)
                .collect(),
            ledger: reading.ledger.iter().map(|r| r.record.clone()).collect(),
            ledger_ids: [APP, WEB]
                .iter()
                .map(|o| {
                    (
                        o.to_string(),
                        LedgerProject::Project(maya_laptop.ids().canonical_project(o)),
                    )
                })
                .collect(),
            names,
            now: Some(now),
            today: TODAY.into(),
            ..Seen::default()
        };
        let page = views::page(&seen, catalog.of(APP).unwrap());
        assert_eq!(
            page.activity.days[6].turns, 5,
            "the desk's 3 and the laptop's 2"
        );
        let text = views::page_lines(&page, now, false);
        assert_eq!(text[0], "app  github.com/acme/app  only you", "{text:#?}");
        assert_eq!(
            text[1], "Repos      github.com/acme/app · github.com/acme/web",
            "{text:#?}"
        );
        assert!(
            text[3].starts_with("           as last reported: ")
                && text[3].contains("desk just now")
                && text[3].contains("laptop just now"),
            "{text:#?}"
        );
        assert_eq!(
            text[5..7],
            ["Lists      cache   0/0", "           docs    0/0"],
            "{text:#?}"
        );
    }

    /// A rename: Dana's notes repository moves on her laptop; her rig,
    /// still on the old URL, resolves to the same project, and doctor there
    /// prints the fix.
    fn a_rename_across_two_machines(w: &World, s: &Scratch) {
        let res = s.resolver();
        let (dana_laptop, dana_rig) = (w.dana.personal(&w.url, 0), w.dana.personal(&w.url, 1));
        let (dl, dr) = (s.daemon("dana-laptop"), s.daemon("dana-rig"));
        let notes = s.repo("dana/notes", "https://github.com/acme/notes");
        let before = projects::reconcile(&dl, Some(&*dana_laptop), s.resolve(&notes));
        assert_eq!(
            filed(&dl, Some(&*dana_laptop), &before.key().unwrap(), "draft"),
            NOTES
        );
        s.git(
            &notes,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/acme/notebook",
            ],
        );
        assert_eq!(
            origin_of(&projects::reconcile(
                &dl,
                Some(&*dana_laptop),
                s.resolve(&notes)
            )),
            (NOTEBOOK, NOTES, "notes")
        );
        assert_eq!(
            projects::take_notices(&dl),
            [
                "notes now follows github.com/acme/notebook (was github.com/acme/notes). Lists and rules stay with it."
            ]
        );
        let old = s.repo("dana-rig/notes", "git@github.com:acme/notes.git");
        assert_eq!(
            origin_of(&projects::reconcile(&dr, Some(&*dana_rig), s.resolve(&old))),
            (NOTES, NOTES, "notes")
        );
        assert_eq!(
            projects::catalog(&dr, Some(&*dana_rig), &res, Vec::new())
                .name("notes", None)
                .unwrap()
                .origin,
            NOTEBOOK
        );
        assert_eq!(
            projects::moved(&dr, Some(&*dana_rig), &old)
                .expect("doctor names the move")
                .1,
            "git remote set-url origin git@github.com:acme/notebook.git"
        );
    }

    /// An admin's share: Maya shares app with web as part of it; her
    /// unfinished lists move into the project, and Dana's two homes read
    /// it, its status lines and its activity.
    fn an_admins_share(w: &World) {
        let maya_desk = w.maya.personal(&w.url, 0);
        let t = Target {
            origin: APP.into(),
            alias: "app".into(),
            name: "app".into(),
            also: vec![WEB.into()],
        };
        let share::Shared::Shared {
            project: id,
            readers,
        } = share::share(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            &w.ws,
            NAME,
            &t,
            T + 100,
        )
        .unwrap()
        else {
            panic!("an admin's share is made")
        };
        assert_eq!(readers, 2);
        let mw = w.maya.workspace(&w.ws, 0);
        let mp = project(&mw, APP);
        assert_eq!(project(&mw, WEB).id, id, "web is shared as part of it");
        let store = ProjectStore::open(&w.maya.me(0), &mw, &mp);
        share::adopt(&mw, &mp, &store, &maya_desk).unwrap();
        assert!(
            maya_desk.lists(None).unwrap().is_empty(),
            "no personal copy of an unfinished list remains"
        );
        let laptop = scopes(w, &w.maya, 1, T + 150);
        laptop
            .mirror(&session(
                &w.maya.devices[1],
                APP,
                "0190f3c2-0000-7000-8000-0000000000c1",
            ))
            .unwrap();
        // Its day, as the ledger writer copies it after writing the
        // laptop's own: app's and web's activity here summed and stamped
        // with the newer of the two, nothing of another project's.
        let days = [
            day(Some(APP), TODAY, 2, 20),
            day(Some(WEB), TODAY, 1, 5),
            day(Some(NOTES), TODAY, 9, 90),
            day(Some(APP), YESTERDAY, 4, 40),
        ];
        let origin_at = |i: usize| days[i].project.as_deref().unwrap();
        laptop
            .mirror_activity(&[
                (origin_at(0), &rec(&days[0], "2026-12-12T08:00:00Z")),
                (origin_at(1), &rec(&days[1], "2026-12-12T09:00:00Z")),
                (origin_at(2), &rec(&days[2], "2026-12-12T10:00:00Z")),
            ])
            .unwrap();
        // A later pass sends yesterday's day too, and leaves today's, which
        // the store holds already, as it is.
        let later = scopes(w, &w.maya, 1, T + 160);
        later
            .mirror_activity(&[
                (origin_at(0), &rec(&days[0], "2026-12-12T11:00:00Z")),
                (origin_at(1), &rec(&days[1], "2026-12-12T09:00:00Z")),
                (origin_at(3), &rec(&days[3], "2026-12-11T09:00:00Z")),
            ])
            .unwrap();
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            let v = ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, WEB))
                .view()
                .unwrap();
            assert!(v.refused.is_empty(), "{:?}", v.refused);
            let record = v.record.clone().unwrap();
            assert_eq!(
                record.repos.iter().map(|r| r.current()).collect::<Vec<_>>(),
                [APP, WEB]
            );
            assert_eq!(keys(&v), ["cache", "docs"]);
            assert_eq!((v.status.len(), v.activity.len()), (1, 2));
            let today = v.activity.iter().find(|d| d.part.day == TODAY).unwrap();
            assert_eq!(
                (today.part.activity, today.part.written_at.as_str()),
                (
                    Activity {
                        sessions: 2,
                        turns: 3,
                        active_minutes: 25
                    },
                    "2026-12-12T09:00:00Z"
                ),
                "one record for the project's day"
            );
            assert!(
                v.activity
                    .iter()
                    .any(|d| d.part.day == YESTERDAY && d.part.activity.turns == 4),
                "{:?}",
                v.activity
            );
            assert!(
                v.status[0].record.task.history.is_empty(),
                "never a transcript"
            );
        }
    }

    /// A member's share request, answered in one step: Dana's notebook.
    fn a_members_request(w: &World) {
        let t = Target {
            origin: NOTEBOOK.into(),
            alias: "notes".into(),
            name: "notes".into(),
            also: Vec::new(),
        };
        let share::Shared::Requested { id: asked } = share::share(
            &w.dana.me(0),
            &w.dana.devices[0].device,
            &w.ws,
            NAME,
            &t,
            T + 200,
        )
        .unwrap() else {
            panic!("a member's share is a request")
        };
        assert!(
            w.dana.workspace(&w.ws, 1).find(NOTEBOOK).is_none(),
            "nothing shared until an admin says yes"
        );
        let open = share::requests(&w.maya.me(1), &w.maya.devices[1].device, &w.ws).unwrap();
        assert_eq!(
            open.iter()
                .map(|r| (r.id.as_str(), r.target.origin.as_str()))
                .collect::<Vec<_>>(),
            [(asked.as_str(), NOTEBOOK)]
        );
        let (_, done) = share::approve(
            &w.maya.me(1),
            &w.maya.devices[1].device,
            &w.ws,
            NAME,
            &asked,
            T + 210,
        )
        .unwrap();
        assert!(matches!(done, share::Shared::Shared { readers: 2, .. }));
        let dw = w.dana.workspace(&w.ws, 1);
        assert_eq!(
            ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, NOTEBOOK))
                .view()
                .unwrap()
                .record
                .unwrap()
                .alias,
            "notes"
        );
    }

    /// Open follow and mute: Dana mutes app on her laptop. It sorts last in
    /// her overview and changes nobody's access; following again puts it
    /// back.
    fn follow_and_mute(w: &World) {
        let home = &w.dana.devices[0].home;
        let overview = || {
            let dw = w.dana.workspace(&w.ws, 0);
            let prefs = Prefs::load(home);
            let shared = dw
                .projects()
                .into_iter()
                .map(|p| views::Shared {
                    id: p.hex(),
                    workspace: NAME.into(),
                    restricted: p.restricted.clone(),
                    followed: prefs.followed(&p.hex()),
                    view: ProjectStore::open(&w.dana.me(0), &dw, &p).view().unwrap(),
                })
                .collect();
            let o = views::overview(&Seen {
                shared,
                now: Some(jiff::Timestamp::now()),
                today: TODAY.into(),
                ..Seen::default()
            });
            o.projects
                .into_iter()
                .map(|r| (r.alias, r.follow.unwrap_or_default()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            overview(),
            [
                ("app".to_string(), "followed".to_string()),
                ("notes".into(), "followed".into())
            ]
        );
        let hex = project(&w.maya.workspace(&w.ws, 0), APP).hex();
        let mut prefs = Prefs::load(home);
        prefs.follow.insert(hex.clone(), false);
        prefs.save(home).unwrap();
        assert_eq!(
            overview(),
            [
                ("notes".to_string(), "followed".to_string()),
                ("app".into(), "muted".into())
            ]
        );
        assert!(
            project(&w.dana.workspace(&w.ws, 0), APP).reads
                && project(&w.maya.workspace(&w.ws, 0), APP).reads,
            "a mute is this machine's alone"
        );
        prefs.follow.insert(hex, true);
        prefs.save(home).unwrap();
        assert_eq!(overview()[0].1, "followed");
    }

    /// Restricted to the named cluster design, Maya's and Dana's: both still
    /// read it, under a key made for the cluster. What Dana's laptop holds
    /// of it.
    fn restricted_to_a_named_cluster(w: &World) -> share::Project {
        let home = &w.dana.devices[0].home;
        admin(w, Change::CreateCluster("design".into()), T + 300);
        admin(
            w,
            Change::ClusterAdd("design".into(), w.maya.chain.root()),
            T + 301,
        );
        admin(
            w,
            Change::ClusterAdd("design".into(), w.dana.chain.root()),
            T + 302,
        );
        assert_eq!(
            share::restrict(
                &w.maya.me(0),
                &w.maya.devices[0].device,
                &w.ws,
                NAME,
                APP,
                "design",
                T + 310
            )
            .unwrap(),
            2
        );
        let held = project(&w.dana.workspace(&w.ws, 0), APP);
        assert!(
            held.reads
                && held.current
                && held.keys.generation() > 1
                && held.restricted.as_deref() == Some("design"),
            "{held:?}"
        );
        // Each writer's process reseals what it wrote under the new key.
        for i in 0..2 {
            assert!(scopes(w, &w.maya, i, T + 315).find(APP).is_some());
        }
        let dana = scopes(w, &w.dana, 0, T + 320);
        dana.mirror(&session(
            &w.dana.devices[0],
            APP,
            "0190f3c2-0000-7000-8000-0000000000d1",
        ))
        .unwrap();
        assert_eq!(
            share::take_notices(home),
            [share::notice_line("app", NAME, 1)],
            "told once that her status here is visible"
        );
        let v = maya_view(w);
        assert!(v.refused.is_empty(), "{:?}", v.refused);
        assert_eq!(
            (v.status.len(), keys(&v).len(), v.activity.len()),
            (2, 2, 2),
            "both people's lines, Maya's lists and days, all under the new key"
        );
        held
    }

    /// A removal with key rotation: Dana leaves the cluster. The next admin
    /// device online makes the key again; her machines stop publishing,
    /// and what Maya writes next is closed to `held`, the keys she kept.
    fn a_removal_rotates_the_key(w: &World, held: &share::Project) {
        let home = &w.dana.devices[0].home;
        // What her laptop holds of it: a list of the project.
        let now = jiff::Timestamp::now();
        let cached = list(APP, "cached", "working");
        Store::update(home, now, |s| {
            s.adopt([&cached], now);
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert!(lists_here(home).iter().any(|(p, _)| p == APP));
        admin(
            w,
            Change::ClusterRemove("design".into(), w.dana.chain.root()),
            T + 400,
        );
        let after = project(&admin_online(w, T + 401), APP);
        assert!(
            after.current && after.keys.generation() > held.keys.generation(),
            "rotated: {held:?} → {after:?}"
        );
        assert!(
            scopes(w, &w.dana, 0, T + 402).find(APP).is_none()
                && scopes(w, &w.dana, 1, T + 402).find(APP).is_none(),
            "stopped publishing to app"
        );
        assert!(
            !lists_here(home).iter().any(|(p, _)| p == APP),
            "dropped what she held"
        );
        let ms = ProjectStore::open(
            &w.maya.me(1),
            &w.maya.workspace(&w.ws, 1),
            &project(&w.maya.workspace(&w.ws, 1), APP),
        );
        ms.put_list(&list(APP, "after", "working")).unwrap();
        // Maya's machines reseal what they wrote under the new key.
        for i in 0..2 {
            assert!(scopes(w, &w.maya, i, T + 403).find(APP).is_some());
        }
        let dana = w
            .maya
            .workspace(&w.ws, 1)
            .list
            .person(&w.dana.chain.root())
            .unwrap()
            .name
            .clone();
        let lines: Vec<String> = maya_view(w).status.iter().map(|l| l.who.clone()).collect();
        assert!(
            lines.len() == 1 && !lines.contains(&dana),
            "Dana's line is no longer taken: {lines:?}"
        );
        let theirs = ProjectStore::open(&w.dana.me(0), &w.dana.workspace(&w.ws, 0), held)
            .view()
            .unwrap();
        assert!(
            !keys(&theirs).contains(&"after".to_string())
                && theirs.refused.iter().any(|r| r.starts_with("list")),
            "{theirs:?}"
        );
    }

    /// The non-reader's hint, then adoption: Dana keeps working in app,
    /// personally, and is told once; let back into design, her unfinished
    /// list for the repo moves into the project.
    fn a_non_readers_hint_then_adoption(w: &World) {
        let home = &w.dana.devices[0].home;
        let dana_rig = w.dana.personal(&w.url, 1);
        let rig = &w.dana.devices[1];
        put_personal(&rig.api, &dana_rig, &list(APP, "fix", "working"));
        let laptop = scopes(w, &w.dana, 0, T + 410);
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-0000000000d2",
            ))
            .unwrap();
        laptop
            .mirror(&session(
                &w.dana.devices[0],
                APP,
                "0190f3c2-0000-7000-8000-0000000000d2",
            ))
            .unwrap();
        assert_eq!(
            share::take_notices(home),
            [
                "Acme has a project for this repo, but you can't see it yet. Ask an admin to add you to the cluster design"
            ]
        );
        assert!(scopes(w, &w.dana, 1, T + 411).find(APP).is_none());
        assert!(
            dana_rig
                .lists(None)
                .unwrap()
                .iter()
                .any(|h| h.record.list.key == "fix"),
            "her work stays personal meanwhile"
        );
        admin(
            w,
            Change::ClusterAdd("design".into(), w.dana.chain.root()),
            T + 500,
        );
        admin_online(w, T + 501);
        assert!(
            scopes(w, &w.dana, 1, T + 502).find(APP).is_some(),
            "she reads it again"
        );
        assert!(
            !dana_rig
                .lists(None)
                .unwrap()
                .iter()
                .any(|h| h.record.list.key == "fix"),
            "moved, no personal copy left"
        );
        let v = maya_view(w);
        let dana_name = w
            .maya
            .workspace(&w.ws, 1)
            .list
            .person(&w.dana.chain.root())
            .unwrap()
            .name
            .clone();
        assert!(
            v.lists
                .iter()
                .any(|l| l.who == dana_name && l.record.list.key == "fix"),
            "{:?}",
            v.lists
                .iter()
                .map(|l| (&l.who, &l.record.list.key))
                .collect::<Vec<_>>()
        );
    }

    /// The spec's whole path, on the stand-in, two people with two homes
    /// each: a personal project seen whole from both of Maya's machines
    /// (lists, its record, the ledger summed), add-repo, a rename (Dana's,
    /// her rig still on the old URL), an admin's share, a member's share
    /// request answered in one step, open follow and mute, a restriction
    /// to a named cluster, a removal rotating the key, and the removed
    /// person's hint followed by adoption once she is let back.
    #[test]
    fn pj11_the_end_to_end_suite_passes_on_the_stand_in() {
        let w = world("pj11-e2e", "business");
        let s = Scratch::new("pj11-e2e");
        personal_project_across_two_machines_with_add_repo(&w, &s);
        a_rename_across_two_machines(&w, &s);
        an_admins_share(&w);
        a_members_request(&w);
        follow_and_mute(&w);
        let held = restricted_to_a_named_cluster(&w);
        a_removal_rotates_the_key(&w, &held);
        a_non_readers_hint_then_adoption(&w);
    }

    /// The ledger writer's own pass, with the process's shared projects
    /// installed as the daemon installs them: each day it writes reaches
    /// the shared project's store as its activity part, and a changed day
    /// replaces it. The install is the process's for good, so this runs
    /// under nextest only, where each test is its own process (`make`'s
    /// gates); under `cargo test` it would reach every other test.
    #[test]
    fn pj11_the_ledger_writer_copies_a_days_activity_to_its_shared_project() {
        if std::env::var_os("NEXTEST").is_none() {
            eprintln!("skipped: installs the process's shared projects, so nextest only");
            return;
        }
        let w = world("pj11-ledger", "business");
        let t = Target {
            origin: APP.into(),
            alias: "app".into(),
            name: "app".into(),
            also: Vec::new(),
        };
        // Shared now: the installed view opens at the clock's time, and
        // holds a people list signed long before it stale.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let share::Shared::Shared { .. } = share::share(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            &w.ws,
            NAME,
            &t,
            now,
        )
        .unwrap() else {
            panic!("an admin's share is made")
        };
        let once = std::sync::Mutex::new(Some((
            w.maya.opener(&w.url, &w.ws, 1),
            w.maya.personal(&w.url, 1),
        )));
        share::install(Box::new(move || {
            once.lock()
                .unwrap()
                .take()
                .ok_or_else(|| "opened once".to_string())
        }));
        let mut laptop = Ledger::of(&w, &w.maya, 1);
        let turns = |n: usize| {
            let dw = w.dana.workspace(&w.ws, 0);
            let v = ProjectStore::open(&w.dana.me(0), &dw, &project(&dw, APP))
                .view()
                .unwrap();
            assert!(v.refused.is_empty(), "{:?}", v.refused);
            assert_eq!(v.activity.len(), n, "{:?}", v.activity);
            v.activity
                .first()
                .map(|d| (d.part.day.clone(), d.part.activity.turns))
        };
        laptop.publish(APP, 3);
        assert_eq!(turns(1), Some((TODAY.into(), 3)));
        laptop.publish(APP, 5);
        assert_eq!(turns(1), Some((TODAY.into(), 5)));
        laptop.publish(NOTES, 9);
        assert_eq!(
            turns(1),
            Some((TODAY.into(), 5)),
            "another project's day stays out"
        );
    }

    /// A personal Project record, renamed on the desk (version 2), then
    /// rolled back — the stand-in serves version 1, un-renaming it — and
    /// forked: the laptop, which never saw version 2 (it can't tell),
    /// writes its own version 2 over the version 1 served. The desk
    /// refuses both; its rename stands.
    fn a_project_record_rolled_back_and_forked(w: &World) {
        let s = Scratch::new("pj11-hostile");
        let res = s.resolver();
        let (desk, laptop) = (w.maya.personal(&w.url, 0), w.maya.personal(&w.url, 1));
        let (md, ml) = (s.daemon("desk"), s.daemon("laptop"));
        let follows = |dir: &Path, sh: &gruntas_harness::sync::shared_lists::Shared| {
            projects::catalog(dir, Some(sh), &res, Vec::new())
                .name("app", None)
                .map(|k| (k.origin.clone(), k.name.clone()))
                .unwrap()
        };
        let refusal = |dir: &Path| {
            projects::kept(dir)
                .iter()
                .filter_map(|k| k.refused.clone())
                .collect::<Vec<_>>()
        };
        let repo = s.repo("app", "https://github.com/acme/app");
        let base = projects::catalog(&md, Some(&*desk), &res, vec![APP.into()])
            .of(APP)
            .unwrap()
            .clone();
        projects::change(&md, Some(&*desk), &base, |r| r.name = "App".into()).unwrap();
        projects::reconcile(&md, Some(&*desk), s.resolve(&repo));
        s.git(
            &repo,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/acme/application",
            ],
        );
        projects::reconcile(&md, Some(&*desk), s.resolve(&repo));
        assert_eq!(follows(&md, &desk), (MOVED.to_string(), "App".to_string()));
        let record_id = desk
            .ids()
            .project_record(&desk.ids().canonical_project(APP))
            .to_string();
        hostile(&w.url, &format!("serve&id={record_id}&index=0"));
        assert_eq!(follows(&md, &desk).0, MOVED, "refused: never un-renamed");
        assert!(
            refusal(&md)
                .iter()
                .any(|r| r.contains("rollback") || r.contains("version 1")),
            "{:?}",
            refusal(&md)
        );
        assert_eq!(
            follows(&ml, &laptop).0,
            APP,
            "a machine with no pin takes what it is served"
        );
        let un = projects::catalog(&ml, Some(&*laptop), &res, Vec::new())
            .name("app", None)
            .unwrap()
            .clone();
        projects::change(&ml, Some(&*laptop), &un, |r| r.name = "Forked".into()).unwrap();
        assert_eq!(
            follows(&md, &desk),
            (MOVED.to_string(), "App".to_string()),
            "the fork is refused"
        );
        assert!(
            refusal(&md)
                .iter()
                .any(|r| r.contains("conflicting version 2")),
            "{:?}",
            refusal(&md)
        );
    }

    /// A stale ledger: the desk reports 4 turns, then 9; the stand-in serves
    /// the first again. The laptop, which read 9, keeps it and says so; a
    /// reader that never did shows 4, at the time it was reported — never
    /// a sum, never a figure no machine wrote.
    fn a_stale_ledger(w: &World) {
        let desk = w.maya.personal(&w.url, 0);
        let (mut desk_ledger, laptop_ledger) =
            (Ledger::of(w, &w.maya, 0), Ledger::of(w, &w.maya, 1));
        let today = |r: &Reading| {
            r.ledger
                .iter()
                .filter(|x| x.record.day == TODAY)
                .map(|x| (x.record.activity.turns, x.record.written_at.clone()))
                .collect::<Vec<_>>()
        };
        let cache = w.root.join("laptop-cache");
        desk_ledger.publish(APP, 4);
        let first = today(&laptop_ledger.read(&cache));
        std::thread::sleep(Duration::from_millis(1100));
        desk_ledger.publish(APP, 9);
        assert_eq!(today(&laptop_ledger.read(&cache))[0].0, 9);
        let ledger_id = desk
            .ids()
            .ledger(
                &w.maya.devices[0].device.id(),
                &LedgerProject::Project(desk.ids().canonical_project(APP)),
                TODAY,
            )
            .to_string();
        hostile(&w.url, &format!("serve&id={ledger_id}&index=0"));
        let held = laptop_ledger.read(&cache);
        assert_eq!(today(&held)[0].0, 9, "the newer figure is kept");
        assert!(
            held.notes
                .iter()
                .chain(held.machines.iter().flat_map(|m| &m.reports))
                .any(|n| n.contains("a ledger record was refused")),
            "{:?}",
            held.notes
        );
        assert_eq!(
            today(&laptop_ledger.read(&w.root.join("never-saw"))),
            first,
            "as last reported, at its older time"
        );
    }

    /// A shared project's record and activity, rolled back. Maya renames the
    /// shared project (its record's version 2) and her laptop reports 3
    /// turns, then 8; Dana's laptop reads both. The stand-in serves the
    /// first of each again: her laptop refuses both, never showing the
    /// older name or figure; her rig, which never read the newer, shows
    /// them as last reported.
    fn a_shared_projects_record_and_activity_rolled_back(w: &World) {
        let share::Shared::Shared { project: id, .. } = w.maya.share(&w.ws, 0, APP).unwrap() else {
            panic!("shared")
        };
        let mw = w.maya.workspace(&w.ws, 1);
        let ms = ProjectStore::open(&w.maya.me(1), &mw, &project(&mw, APP));
        let admin_store = ProjectStore::open(
            &w.maya.me(0),
            &w.maya.workspace(&w.ws, 0),
            &project(&w.maya.workspace(&w.ws, 0), APP),
        );
        let mut record = admin_store.view().unwrap().record.unwrap();
        record.name = "Acme App".into();
        admin_store.put_record(&record).unwrap();
        let laptop = scopes(w, &w.maya, 1, T + 150);
        laptop
            .mirror_activity(&[(
                APP,
                &rec(&day(Some(APP), TODAY, 3, 30), "2026-12-12T09:00:00Z"),
            )])
            .unwrap();
        laptop
            .mirror_activity(&[(
                APP,
                &rec(&day(Some(APP), TODAY, 8, 80), "2026-12-12T10:00:00Z"),
            )])
            .unwrap();
        let dana_view = |i: usize| {
            let dw = w.dana.workspace(&w.ws, i);
            ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, APP))
                .view()
                .unwrap()
        };
        let v = dana_view(0);
        assert_eq!(
            (
                v.record.unwrap().name.as_str(),
                v.activity[0].part.activity.turns
            ),
            ("Acme App", 8)
        );
        hostile(
            &w.url,
            &format!(
                "serve&id={}&index=0",
                ms.ids().project_record(&ProjectId(id))
            ),
        );
        let laptop_dev = w.maya.devices[1].device.id();
        hostile(
            &w.url,
            &format!(
                "serve&id={}&index=0",
                ms.ids()
                    .ledger(&laptop_dev, &LedgerProject::Project(ProjectId(id)), TODAY)
            ),
        );
        let v = dana_view(0);
        assert!(
            v.record.is_none() && v.activity.is_empty(),
            "never the older name or figure: {v:?}"
        );
        assert_eq!(v.refused.len(), 2, "{:?}", v.refused);
        assert!(
            v.refused.iter().any(|r| r.starts_with("project record"))
                && v.refused.iter().any(|r| r.starts_with("ledger record")),
            "{:?}",
            v.refused
        );
        let rig = dana_view(1);
        assert_eq!(
            (
                rig.record.unwrap().name.as_str(),
                rig.activity[0].part.activity.turns,
                rig.activity[0].part.written_at.as_str()
            ),
            ("app", 3, "2026-12-12T09:00:00Z")
        );
    }

    /// A share no admin signed, injected: every machine refuses the list,
    /// and none publishes to or reads a project on it.
    fn an_injected_share(w: &World) {
        let dw = w.dana.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = Share {
            project: [0x5a; 32],
            generation: 1,
            keys: [7; WRAPPED_KEYS_LEN],
            tags: vec![dw.tag(WEB).unwrap()],
        };
        let e = l
            .next_entry(Change::Share(forged), by(&w.dana, 0), T + 400)
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.maya, 1), (&w.dana, 0), (&w.dana, 1)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused"
            );
            assert!(share::read(&who.me(i), &who.devices[i].device, &w.ws).is_err());
            assert!(scopes(w, who, i, T + 500).scoped.is_empty());
        }
    }

    /// A withheld share entry. Dana's laptop read the share; her rig didn't.
    /// The stand-in serves the list as it was before it: the laptop refuses
    /// the rollback, and the rig sees no project — undercounted, never
    /// forged. Her work stays personal.
    fn a_withheld_share_entry() {
        let w = world("pj11-withheld", "");
        let before = pinned(people::read(&w.maya.me(0), &w.ws).unwrap())
            .head()
            .seq;
        w.maya.share(&w.ws, 0, APP).unwrap();
        assert!(w.dana.workspace(&w.ws, 0).find(APP).is_some());
        withhold(&w.url, &w.ws, before + 1);
        for (who, i) in [(&w.dana, 0), (&w.maya, 0)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused",
                "{} read the share",
                who.name
            );
            assert!(scopes(&w, who, i, T + 200).scoped.is_empty());
        }
        assert!(
            w.dana.workspace(&w.ws, 1).find(APP).is_none(),
            "the rig never saw it: no project"
        );
        let rig = scopes(&w, &w.dana, 1, T + 200);
        rig.mirror(&session(
            &w.dana.devices[1],
            APP,
            "0190f3c2-0000-7000-8000-0000000000e1",
        ))
        .unwrap();
        assert!(rig.scoped.is_empty() && share::take_notices(&w.dana.devices[1].home).is_empty());
    }

    /// A reader no admin signed, injected onto a restricted project.
    fn an_injected_reader() {
        let w = world("pj11-reader", "business");
        w.maya.share(&w.ws, 0, APP).unwrap();
        admin(&w, Change::CreateCluster("design".into()), T + 110);
        admin(
            &w,
            Change::ClusterAdd("design".into(), w.maya.chain.root()),
            T + 111,
        );
        share::restrict(
            &w.maya.me(0),
            &w.maya.devices[0].device,
            &w.ws,
            NAME,
            APP,
            "design",
            T + 120,
        )
        .unwrap();
        assert!(!project(&w.dana.workspace(&w.ws, 0), APP).reads);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let e = l
            .next_entry(
                Change::ClusterAdd("design".into(), w.dana.chain.root()),
                by(&w.dana, 0),
                T + 200,
            )
            .sign(&w.dana.devices[0].signing)
            .unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.dana, 0), (&w.dana, 1)] {
            assert_eq!(
                people::read(&who.me(i), &w.ws).unwrap_err().code,
                "people_list_refused"
            );
            assert!(scopes(&w, who, i, T + 300).scoped.is_empty());
        }
    }

    /// The hostile registry: it rolls back a Project record (un-renaming
    /// it) and forks it, serves a stale ledger, rolls back a shared
    /// project's record and activity, withholds a share entry, and injects
    /// a share and a reader no admin signed. Each is refused, or shown as
    /// last reported by a machine that never saw newer.
    #[test]
    fn pj11_every_hostile_case_is_refused_or_shown_as_last_reported() {
        let w = world("pj11-hostile", "");
        hostile(&w.url, "record");
        a_project_record_rolled_back_and_forked(&w);
        a_stale_ledger(&w);
        a_shared_projects_record_and_activity_rolled_back(&w);
        an_injected_share(&w);
        a_withheld_share_entry();
        an_injected_reader();
    }
}

/// WSROT — Rotate the workspace key when a person is removed from the
/// workspace (a follow-up PJ11 filed). Its vectors for a generation-2
/// entry after a removal are `rotation` in
/// `crates/gruntas-core/tests/fixtures/project_entry_vectors.json`.
mod wsrot {
    use super::pj09::*;
    use super::pj10::{admin, scopes, withhold};
    use gruntas_client::pairing::PairingCode;
    use gruntas_client::people_list::{Change, KeyEntry, Share};
    use gruntas_client::workspace_key::{ProjectKeys, WorkspaceKey};
    use gruntas_harness::sync::people;
    use gruntas_harness::sync::project_share::{self as share, ProjectStore, Shared, Workspace};

    const DAY: u64 = 24 * 60 * 60;

    /// `name` joins Maya's workspace with one machine, at `at`: a member.
    fn joins(w: &World, name: &str, at: u64) -> Who {
        let who = person(&w.url, &w.root, name, "", &["laptop"]);
        w.maya.devices[0]
            .api
            .invite_member(&w.ws, &who.email)
            .unwrap();
        let member = w.maya.devices[0]
            .api
            .members(&w.ws)
            .unwrap()
            .into_iter()
            .find(|m| m.user_id == who.user)
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::scope(|s| {
            let admin = s.spawn(|| {
                people::invite(
                    &w.maya.me(0),
                    &w.ws,
                    &member,
                    |c| tx.send(c.to_string()).unwrap(),
                    &fast(),
                    at,
                )
            });
            people::join(
                &who.me(0),
                PairingCode::parse(&rx.recv().unwrap()).unwrap(),
                None,
                &fast(),
            )
            .unwrap();
            admin.join().unwrap().unwrap();
        });
        who
    }

    /// Ravi joins: a third person, a member, who stays.
    fn ravi(w: &World) -> Who {
        joins(w, "ravi", T + 20)
    }

    /// The stand-in, playing a hostile registry, serves `user`'s device list
    /// to co-members cut to its first `keep` entries; with None, whole.
    fn cut_device_list(url: &str, user: &str, keep: Option<u64>) {
        use std::io::{Read as _, Write as _};
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let keep = keep.map(|k| format!("&keep={k}")).unwrap_or_default();
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/cut_device_list?user={user}{keep} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    fn generations(w: &Workspace) -> Vec<u32> {
        w.ring.iter().map(WorkspaceKey::generation).collect()
    }

    /// Machine `i` of `who`, an admin's, online: what `keep` does.
    fn online(w: &World, who: &Who, i: usize, at: u64) -> Workspace {
        share::keep(
            &who.me(i),
            &who.devices[i].device,
            who.workspace(&w.ws, i),
            at,
        )
    }

    #[test]
    fn wsrot_removing_a_person_makes_the_next_generation_on_the_next_admin_device_online_and_a_project_shared_after_opens_to_those_left_only()
     {
        let w = world("wsrot-removed", "");
        let ravi = ravi(&w);
        w.maya.share(&w.ws, 0, APP).unwrap();
        // Dana holds generation 1, as everyone on the list does.
        let held = w.dana.workspace(&w.ws, 0).ring;
        assert_eq!(
            held.iter()
                .map(WorkspaceKey::generation)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(generations(&ravi.workspace(&w.ws, 0)), vec![1]);

        // Maya's desk takes Dana off the list: the key is due.
        let l = admin(&w, Change::Remove(w.dana.chain.root()), T + 400);
        assert!(l.workspace_key_due());
        // Maya's laptop is the next admin device online: it makes
        // generation 2, wrapped to those left, once.
        let mw = online(&w, &w.maya, 1, T + 401);
        assert!(!mw.list.workspace_key_due());
        assert_eq!(mw.list.workspace_key().unwrap().generation, 2);
        assert_eq!(generations(&mw), vec![1, 2]);
        assert_eq!(
            online(&w, &w.maya, 1, T + 402)
                .list
                .workspace_key()
                .unwrap()
                .generation,
            2,
            "once"
        );
        for (who, i) in [(&w.maya, 0), (&ravi, 0)] {
            assert_eq!(
                generations(&who.workspace(&w.ws, i)),
                vec![1, 2],
                "{}'s {} holds both",
                who.name,
                who.devices[i].name
            );
        }

        // A project shared after the removal is under generation 2.
        let Shared::Shared {
            project: web,
            readers,
        } = w.maya.share(&w.ws, 0, WEB).unwrap()
        else {
            panic!("an admin's share")
        };
        assert_eq!(readers, 2, "Maya and Ravi");
        let mw = w.maya.workspace(&w.ws, 1);
        let sp = mw.list.project(&web).unwrap().clone();
        assert_eq!(sp.generation, 2);
        // The generations Dana holds open none of it: its keys, nor its
        // record, by the list as it stands, served to her in full.
        for k in &held {
            assert!(ProjectKeys::unwrap(&sp.keys, k, &w.ws, &web).is_err());
        }
        let hers = Workspace {
            ring: held.clone(),
            me: w.dana.chain.root(),
            rotations: Vec::new(),
            ..mw.clone()
        };
        assert!(
            hers.find(WEB).is_none(),
            "she can tell its tag, never open it"
        );
        assert!(
            hers.find(APP).is_some_and(|p| !p.reads),
            "what was shared before reads as closed to her"
        );
        // No generation 2 was wrapped to her.
        let wraps = w.maya.devices[0].api.workspace_keys(&w.ws).unwrap();
        assert!(wraps.iter().any(|x| x.generation == 2), "Maya's is there");
        let wraps = w.dana.devices[0].api.workspace_keys(&w.ws).unwrap();
        assert!(
            !wraps.is_empty() && wraps.iter().all(|x| x.generation == 1),
            "{:?}",
            wraps.iter().map(|x| x.generation).collect::<Vec<_>>()
        );

        // Those left read both: APP, shared under generation 1 (its key
        // made again for them on the removal), and WEB, under 2.
        let mw = online(&w, &w.maya, 1, T + 403);
        for origin in [APP, WEB] {
            let p = project(&mw, origin);
            ProjectStore::open(&w.maya.me(1), &mw, &p)
                .put_list(&list(origin, "cache", "working"))
                .unwrap();
        }
        let rw = ravi.workspace(&w.ws, 0);
        for origin in [APP, WEB] {
            let p = project(&rw, origin);
            assert!(p.reads && p.current, "{origin}: {p:?}");
            let v = ProjectStore::open(&ravi.me(0), &rw, &p).view().unwrap();
            assert!(v.refused.is_empty(), "{origin}: {:?}", v.refused);
            assert_eq!(v.record.unwrap().repos[0].origins[0], origin);
            assert_eq!(v.lists.len(), 1, "{origin}");
        }
    }

    #[test]
    fn wsrot_an_admin_who_shares_before_any_admin_device_was_online_makes_the_next_generation_first()
     {
        let w = world("wsrot-share-first", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let l = admin(&w, Change::Remove(w.dana.chain.root()), T + 400);
        // A share under generation 1 after the removal, which a registry
        // could be handed, is refused by every reader of the list, not only
        // by this client.
        let mw = w.maya.workspace(&w.ws, 1);
        let g1 = mw.ring[0].clone();
        let keys = ProjectKeys::generate();
        let id = keys.project_id(WEB);
        let tag = gruntas_client::workspace_key::origin_tag(&g1, &w.ws, WEB).unwrap();
        let under_g1 = l
            .next_entry(
                Change::Share(Share {
                    project: id,
                    generation: 1,
                    keys: keys.wrap(&g1, &w.ws, &id),
                    tags: vec![tag],
                }),
                by(&w.maya, 0),
                T + 401,
            )
            .sign(&w.maya.devices[0].signing)
            .unwrap();
        let r = l.extend(&under_g1, &mw.chains).unwrap_err();
        assert!(
            r.to_string().contains("workspace key's next generation"),
            "{r}"
        );
        // The admin's share makes generation 2 first, and is under it.
        let Shared::Shared { project: web, .. } = w.maya.share(&w.ws, 0, WEB).unwrap() else {
            panic!("an admin's share")
        };
        let mw = w.maya.workspace(&w.ws, 1);
        assert_eq!(
            (
                mw.list.workspace_key().unwrap().generation,
                mw.list.project(&web).unwrap().generation
            ),
            (2, 2)
        );
    }

    #[test]
    fn wsrot_two_admins_online_at_once_end_on_one_generation() {
        let w = world("wsrot-race", "");
        let ravi = ravi(&w);
        w.maya.share(&w.ws, 0, APP).unwrap();
        admin(&w, Change::AdminOn(ravi.chain.root()), T + 300);
        // Ravi's laptop is wrapped what an admin's needs.
        online(&w, &w.maya, 0, T + 301);
        admin(&w, Change::Remove(w.dana.chain.root()), T + 400);
        // Both admins' machines read the list with the removal, then go.
        let (mw, rw) = (w.maya.workspace(&w.ws, 1), ravi.workspace(&w.ws, 0));
        assert!(mw.list.workspace_key_due() && rw.list.workspace_key_due());
        let barrier = std::sync::Barrier::new(2);
        let done = std::thread::scope(|s| {
            let a = s.spawn(|| {
                barrier.wait();
                share::keep(
                    &w.maya.me(1),
                    &w.maya.devices[1].device,
                    mw.clone(),
                    T + 401,
                )
            });
            let b = s.spawn(|| {
                barrier.wait();
                share::keep(&ravi.me(0), &ravi.devices[0].device, rw.clone(), T + 401)
            });
            [a.join().unwrap(), b.join().unwrap()]
        });
        // Each ends on the one generation 2 the list's chaining took.
        let id = done[0].list.workspace_key().unwrap().id;
        for d in &done {
            assert_eq!(
                (
                    d.list.workspace_key().unwrap().generation,
                    d.list.workspace_key().unwrap().id
                ),
                (2, id)
            );
        }
        // An admin's machine that read the list before that, then goes: it
        // reads the list again under its lock, finds nothing due, and makes
        // no key.
        let late = share::rotate_workspace_key(&ravi.me(0), &ravi.devices[0].device, &rw, T + 402);
        assert!(
            late.is_ok_and(|x| x.list.workspace_keys().len() == 2),
            "read again under the lock: nothing due"
        );
        online(&w, &w.maya, 0, T + 402);
        assert_eq!(online(&w, &ravi, 0, T + 403).list.workspace_keys().len(), 2);
        for (who, i) in [(&w.maya, 0), (&w.maya, 1), (&ravi, 0)] {
            let ws = who.workspace(&w.ws, i);
            assert_eq!(
                generations(&ws),
                vec![1, 2],
                "{}'s {}",
                who.name,
                who.devices[i].name
            );
        }
        // The loser's: a key signed from the list as it was is refused for
        // not chaining, and its wraps, named by no entry, are passed over.
        let l = rw.list.clone();
        let stray = WorkspaceKey::generate(2);
        let entry = l
            .next_entry(
                Change::WorkspaceKey(KeyEntry {
                    generation: 2,
                    id: stray.id(&w.ws),
                    link: stray.link(&rw.ring[0], &w.ws),
                }),
                by(&ravi, 0),
                T + 404,
            )
            .sign(&ravi.devices[0].signing)
            .unwrap();
        assert!(
            ravi.devices[0]
                .api
                .append_people(&w.ws, &[(&entry.bytes[..], &entry.signature[..])])
                .is_err()
        );
        let to: Vec<_> = w.maya.chain.devices().iter().map(|d| d.device).collect();
        let sealed = gruntas_client::workspace_key::seal_to_person_devices(
            &stray,
            &w.ws,
            &ravi.devices[0].device.id(),
            &ravi.devices[0].signing,
            &to,
        )
        .unwrap();
        ravi.devices[0]
            .api
            .put_workspace_key(
                &w.ws,
                2,
                &w.maya.user,
                &ravi.devices[0].device.id().to_string(),
                &sealed,
            )
            .unwrap();
        let mine = w.maya.workspace(&w.ws, 1);
        assert_eq!(generations(&mine), vec![1, 2]);
        assert_ne!(mine.ring[1], stray);
    }

    #[test]
    fn wsrot_a_withheld_removal_is_bounded_by_the_people_lists_staleness_rule() {
        let w = world("wsrot-withheld", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let head = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        assert_eq!(scopes(&w, &w.dana, 0, T + 300).scoped.len(), 1);
        pinned(people::read(&w.maya.me(1), &w.ws).unwrap());
        // Maya's desk takes Dana off; the registry withholds the entry from
        // everyone from then on.
        admin(&w, Change::Remove(w.dana.chain.root()), T + 400);
        withhold(&w.url, &w.ws, head.head().seq + 1);
        // Maya's laptop, not told, makes nothing: it sees no removal.
        let mw = online(&w, &w.maya, 1, T + 401);
        assert_eq!(mw.list.workspace_key().unwrap().generation, 1);
        assert!(!mw.list.workspace_key_due());
        // Dana's machine, not told either, keeps the project while the list
        // it holds is fresh, and no longer: 7 days from its head bound it.
        assert_eq!(scopes(&w, &w.dana, 0, head.time() + DAY).scoped.len(), 1);
        assert!(
            scopes(&w, &w.dana, 0, head.time() + 7 * DAY + 1)
                .scoped
                .is_empty(),
            "stale: nothing"
        );
        // The desk, which signed the removal, sees the rollback, so it is
        // never taken in.
        assert_eq!(
            people::read(&w.maya.me(0), &w.ws).unwrap_err().code,
            "people_list_refused"
        );
    }

    #[test]
    fn wsrot_a_member_not_yet_wrapped_the_new_generation_reads_what_was_shared_before_and_one_who_joins_later_reads_both()
     {
        let w = world("wsrot-fallback", "");
        let ravi = ravi(&w);
        w.maya.share(&w.ws, 0, APP).unwrap();
        admin(&w, Change::Remove(w.dana.chain.root()), T + 400);
        // Ravi's device list can't be read when the rotation is made: he
        // isn't wrapped generation 2.
        cut_device_list(&w.url, &ravi.user, Some(0));
        online(&w, &w.maya, 0, T + 401);
        w.maya.share(&w.ws, 0, WEB).unwrap();
        cut_device_list(&w.url, &ravi.user, None);
        let rw = ravi.workspace(&w.ws, 0);
        assert_eq!(rw.list.workspace_key().unwrap().generation, 2);
        assert_eq!(generations(&rw), vec![1], "the newest he was wrapped");
        assert!(rw.current_key().is_none(), "never shared or wrapped under");
        assert!(
            project(&rw, APP).reads,
            "what was shared before still opens"
        );
        assert!(rw.find(WEB).is_none());
        // A generation-2 wrap the registry labels generation 1 still opens
        // to 2: a reader goes by what a wrap opens to.
        let g2 = w.maya.workspace(&w.ws, 0).ring[1].clone();
        let to: Vec<_> = ravi.chain.devices().iter().map(|d| d.device).collect();
        let sealed = gruntas_client::workspace_key::seal_to_person_devices(
            &g2,
            &w.ws,
            &w.maya.devices[1].device.id(),
            &w.maya.devices[1].signing,
            &to,
        )
        .unwrap();
        w.maya.devices[1]
            .api
            .put_workspace_key(
                &w.ws,
                1,
                &ravi.user,
                &w.maya.devices[1].device.id().to_string(),
                &sealed,
            )
            .unwrap();
        let g1 = w.maya.workspace(&w.ws, 0).ring[0].clone();
        let sealed = gruntas_client::workspace_key::seal_to_person_devices(
            &g1,
            &w.ws,
            &w.maya.devices[1].device.id(),
            &w.maya.devices[1].signing,
            &to,
        )
        .unwrap();
        w.maya.devices[1]
            .api
            .put_workspace_key(
                &w.ws,
                2,
                &ravi.user,
                &w.maya.devices[1].device.id().to_string(),
                &sealed,
            )
            .unwrap();
        assert_eq!(
            generations(&ravi.workspace(&w.ws, 0)),
            vec![1, 2],
            "wraps the registry labels 1 and 2 the wrong way round still open to 2"
        );
        // The next admin device online wraps him the newest itself.
        online(&w, &w.maya, 0, T + 402);
        let desk = w.maya.devices[0].device.id();
        let wrap = ravi.devices[0]
            .api
            .workspace_keys(&w.ws)
            .unwrap()
            .into_iter()
            .find(|x| x.from == desk.to_string() && x.generation == 2)
            .expect("the desk wrapped him generation 2");
        let k = gruntas_client::workspace_key::open_from_admin(
            &wrap.sealed,
            &ravi.workspace(&w.ws, 0).list,
            &desk,
            &w.maya.devices[0].signing.public(),
            &ravi.devices[0].device,
        )
        .unwrap();
        assert_eq!(k.generation(), 2);
        let rw = ravi.workspace(&w.ws, 0);
        assert_eq!(generations(&rw), vec![1, 2]);
        assert!(rw.find(WEB).is_some_and(|p| p.reads));
        // Lena joins after the rotation: wrapped generation 2, she opens 1
        // down its link, and reads both.
        let lena = joins(&w, "lena", T + 500);
        online(&w, &w.maya, 0, T + 501);
        let lw = lena.workspace(&w.ws, 0);
        assert_eq!(generations(&lw), vec![1, 2]);
        for origin in [APP, WEB] {
            let p = project(&lw, origin);
            let v = ProjectStore::open(&lena.me(0), &lw, &p).view().unwrap();
            assert_eq!(
                v.record.map(|r| r.alias),
                Some(origin.rsplit('/').next().unwrap().to_owned()),
                "{origin}"
            );
        }
    }
}
