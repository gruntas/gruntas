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
            let root = PathBuf::from("/tmp").join(format!("gruntas-pj02-{name}-{}", std::process::id()));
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
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always"])
                .args(args)
                .current_dir(dir)
                .env("HOME", self.home())
                .env("XDG_CONFIG_HOME", self.home().join(".config"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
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
            Resolver { home: Some(self.home()), ..Resolver::default() }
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
        std::fs::write(s.home().join(".ssh/conf.d/lab"), "Host nope lab* !labs\n  HostName gitlab.com\n").unwrap();
        std::fs::write(s.home().join("work.gitconfig"), "[url \"git@github.com:\"]\n\tinsteadOf = gh:\n[url \"https://wrong.example/\"]\n\tinsteadOf = gh\n").unwrap();
        std::fs::write(s.home().join(".gitconfig"), format!("[includeIf \"gitdir:{}/\"]\n\tpath = {}\n", s.0.display(), s.home().join("work.gitconfig").display())).unwrap();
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
    fn pj02_table_tests_over_fixture_repos_linked_worktrees_submodule_bare_with_worktrees_orphaned_several_remotes_no_remote_file_origin_includeif_insteadof_ssh_host_aliases() {
        let s = Scratch::new("table");
        person(&s);
        // Linked worktrees: one project, one common directory.
        let main = s.repo("main", &[("origin", "git@github-work:trip1/gruntas")]);
        s.git(&main, &["worktree", "add", "-q", "../main-wt"]);
        std::fs::create_dir_all(main.join("deep/er")).unwrap();
        // A submodule: its own project.
        let lib = s.repo("lib", &[]);
        s.git(&main, &["submodule", "add", "-q", lib.to_str().unwrap(), "vendor/lib"]);
        s.git(&main.join("vendor/lib"), &["remote", "set-url", "origin", "https://gitlab.com/Acme/Lib.git"]);
        // A bare repository with a worktree.
        s.git(&s.0, &["clone", "-q", "--bare", main.to_str().unwrap(), "bare.git"]);
        let bare = s.0.join("bare.git");
        s.git(&bare, &["remote", "set-url", "origin", "ssh://git@altssh.bitbucket.org:443/Acme/Bare.git"]);
        s.git(&bare, &["worktree", "add", "-q", "../bare-wt"]);
        // An orphaned worktree: its main checkout gone.
        let gone = s.repo("gone", &[("origin", "https://github.com/trip1/gone")]);
        s.git(&gone, &["worktree", "add", "-q", "../gone-wt"]);
        std::fs::remove_dir_all(&gone).unwrap();
        // Several remotes, none origin; a sole remote that is not origin.
        let several = s.repo("several", &[("upstream", "https://github.com/trip1/up"), ("fork", "https://github.com/me/up")]);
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
        let Resolution::Project(p) = s.resolve(&s.0.join("main-wt")) else { unreachable!() };
        assert_eq!(p.common_dir, main.join(".git").canonicalize().unwrap(), "a linked worktree shares its main checkout's common directory");
        assert_eq!((p.alias.as_str(), p.remote.as_str(), p.id_origin.as_str()), ("gruntas", "origin", gruntas));
        let Resolution::Project(sub) = s.resolve(&main.join("vendor/lib")) else { unreachable!() };
        assert_ne!(sub.common_dir, p.common_dir, "a submodule is its own repository");

        match s.resolve(&s.0.join("gone-wt")) {
            Resolution::Unresolved(u @ Unresolved::OrphanedWorktree { .. }) => assert!(u.line().contains("git worktree repair"), "{}", u.line()),
            other => panic!("an orphaned worktree is an error naming the repair, never a fallback: {other:?}"),
        }
        match s.resolve(&several) {
            Resolution::Unresolved(Unresolved::SeveralRemotes { remotes }) => assert_eq!(remotes, ["upstream", "fork"]),
            other => panic!("{other:?}"),
        }
        // The sole remote chosen is remembered: adding origin later never
        // flips it.
        s.git(&sole, &["remote", "add", "origin", "https://github.com/someone/else"]);
        assert_eq!(origin(&s.resolve(&sole)), "github.com/trip1/sole");

        // A sole remote that is a local path keeps the repository local only
        // until it has a remote that names a project.
        let backup = s.repo("backup", &[("backup", "/srv/git/backup.git")]);
        local_id(&s.resolve(&backup));
        s.git(&backup, &["remote", "add", "origin", "https://github.com/trip1/backup"]);
        assert_eq!(origin(&s.resolve(&backup)), "github.com/trip1/backup");
        // The cache, from a subdirectory: an edit to an included file (named
        // relative to the work tree) is seen.
        std::fs::write(main.join(".git/remotes.inc"), "").unwrap();
        s.git(&main, &["config", "include.path", "remotes.inc"]);
        let deep = main.join("deep/er");
        assert_eq!(origin(&s.resolver().cached(&deep)), gruntas);
        std::fs::write(main.join(".git/remotes.inc"), "[url \"https://github.com/trip1/moved\"]\n\tinsteadOf = git@github-work:trip1/gruntas\n").unwrap();
        assert_eq!(origin(&s.resolver().cached(&deep)), "github.com/trip1/moved", "the include's edit is seen");
        std::fs::write(main.join(".git/remotes.inc"), "").unwrap();
        assert_eq!(origin(&s.resolver().cached(&deep)), gruntas);
        let (n, f, pth) = (local_id(&s.resolve(&none)), local_id(&s.resolve(&file)), local_id(&s.resolve(&path)));
        assert!(n != f && f != pth && n.len() == 16, "each local project has an id of its own: {n} {f} {pth}");
        assert_eq!(local_id(&s.resolve(&none)), n, "written once, read back");
        assert_eq!(s.resolve(&outside), Resolution::NotARepo);

        // The files-only reading (a hook's fallback) agrees wherever the
        // answer lives in the repository's own config.
        let files = Resolver { home: Some(s.home()), files_only: true, ..Resolver::default() };
        for dir in [&main, &s.0.join("main-wt"), &main.join("vendor/lib"), &bare, &s.0.join("bare-wt"), &sole, &none, &several, &s.0.join("gone-wt"), &outside] {
            assert_eq!(files.resolve(dir).0, s.resolve(dir), "files only: {}", dir.display());
        }
    }

    #[test]
    fn pj02_github_work_alias_mixed_case_https_ssh_github_com_443_and_an_insteadof_shorthand_all_resolve_to_github_com_trip1_gruntas() {
        let s = Scratch::new("canon");
        person(&s);
        for (i, url) in ["git@github-work:trip1/gruntas", "https://github.com/Trip1/Gruntas.git", "ssh://git@ssh.github.com:443/trip1/gruntas", "gh:trip1/gruntas"].into_iter().enumerate() {
            let dir = s.repo(&format!("r{i}"), &[("origin", url)]);
            assert_eq!(origin(&s.resolve(&dir)), "github.com/trip1/gruntas", "{url}");
        }
        // Path case is kept where the host doesn't fold it.
        let other = s.repo("other", &[("origin", "https://git.example.com/Trip1/Gruntas.git")]);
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
                let factory: server::Factory = Box::new(|_, _| Err(gruntas_harness::engine::EngineError::new("no_sessions", "this test runs none")));
                server::run(server::Options { socket, idle: None, gruntas_version: "test".into(), ..Default::default() }, factory)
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
            let r = Registration { session_id: session.into(), harness: PluginHarness::Claude, harness_pid: Some(std::process::id()), config_home: None, cwd: Some(cwd.display().to_string()), repository: None, transcript_path: None, attendance: None };
            gruntas_harness::hook::send(&self.socket(), &cwd.display().to_string(), "test", Activity::Register(r)).unwrap();
        }

        /// A list written by `session`'s agent: the project it was filed
        /// under, or the refusal's words.
        fn list(&self, session: &str, key: &str) -> Result<String, String> {
            let a = Activity::List { session_id: session.into(), key: key.into(), title: "Work".into(), reference: None, tasks: Vec::new(), state: None, pr: None };
            gruntas_harness::hook::ask(&self.socket(), "/", "test", a).map(|a| a.list.expect("a list").project).map_err(|(_, why)| why)
        }

        /// The project the daemon's status files `session` under, once it
        /// is `want`.
        fn status_project(&self, session: &str, want: Option<&str>) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let tasks = gruntas_harness::daemon::tasks::Tasks::read(&self.dir());
                let got = tasks.get(session).and_then(|t| t.metadata.gruntas.project.as_ref().map(|p| p.value.clone()));
                if got.as_deref() == want {
                    return;
                }
                assert!(Instant::now() < deadline, "status files {session} under {got:?}, not {want:?}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    #[test]
    fn pj02_several_remotes_none_origin_the_session_runs_status_shows_unresolved_and_a_list_write_is_refused_with_the_pick_a_remote_line() {
        let s = Scratch::new("unres");
        let repo = s.repo("repo", &[("upstream", "https://github.com/trip1/app"), ("fork", "https://github.com/me/app")]);
        let d = Daemon::up(&s);
        d.register("s1", &repo);
        // It runs: registered, its status kept, under `unresolved`.
        d.status_project("s1", Some(project::UNRESOLVED));
        let why = d.list("s1", "work").unwrap_err();
        assert!(why.contains("pick one: gruntas project remote <name>"), "{why}");
        // The session start shows the fix (the hook's warning).
        let warning = gruntas_harness::hook::unresolved_warning(PluginHarness::Claude, Some(repo.to_str().unwrap())).unwrap();
        assert!(warning.contains("gruntas project remote <name>"), "{warning}");
        // Picking a remote resolves it, the session's status included.
        project::choose_remote(&repo, "upstream").unwrap();
        assert_eq!(d.list("s1", "work").unwrap(), "github.com/trip1/app");
        gruntas_harness::hook::send(&d.socket(), "/", "test", Activity::Active { session_id: "s1".into() }).unwrap();
        d.status_project("s1", Some("github.com/trip1/app"));
        assert!(project::choose_remote(&repo, "nope").unwrap_err().contains("Its remotes: upstream, fork"));
        s.git(&repo, &["remote", "add", "mirror", "/srv/git/app.git"]);
        assert!(project::choose_remote(&repo, "mirror").unwrap_err().contains("names no project"), "a path remote is refused");
        assert_eq!(project::resolve(&repo).key().as_deref(), Some("github.com/trip1/app"), "and the choice stands");
    }

    #[test]
    fn pj02_a_repo_with_no_remote_gets_local_id_moving_the_folder_keeps_it_and_its_list_works_and_never_syncs() {
        let s = Scratch::new("local");
        let repo = s.repo("scratch", &[]);
        let Resolution::Local(l) = project::resolve(&repo) else { panic!("a repo with no remote is a local project") };
        let key = format!("local:{}", l.id);
        assert_eq!(project::resolve(&repo).key().as_deref(), Some(key.as_str()));
        // Moved: the same id, read from its common git directory.
        let moved = s.0.join("elsewhere");
        std::fs::rename(&repo, &moved).unwrap();
        assert_eq!(project::resolve(&moved).key().as_deref(), Some(key.as_str()));
        let d = Daemon::up(&s);
        d.register("s1", &moved);
        d.status_project("s1", Some(&key));
        assert_eq!(d.list("s1", "scratch-work").unwrap(), key, "a local project's list works");
        let store = gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(store.list(&key, "scratch-work").is_some());
        // Never syncs: nothing waits to be sent to the store.
        let outbox = std::fs::read_to_string(d.dir().join("list-outbox.json")).unwrap_or_default();
        assert!(!outbox.contains(&key), "a local project's list never leaves this machine: {outbox}");
        // Gaining an origin adopts it, with its unfinished list.
        s.git(&moved, &["remote", "add", "origin", "https://github.com/trip1/scratch"]);
        assert_eq!(d.list("s1", "other").unwrap(), "github.com/trip1/scratch");
        let store = gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(store.list("github.com/trip1/scratch", "scratch-work").is_some() && store.list(&key, "scratch-work").is_none(), "adopted with its unfinished list");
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
        std::fs::write(s.0.join(gruntas_api::home::CONFIG), r#"{"permissionPrompts":"allow"}"#).unwrap();
        let input = serde_json::json!({"command": "rm -rf build"});
        let held = gruntas_harness::daemon::held::open(&d.dir(), &sessions, "s1", "Bash", &input, None, gruntas_client::project::resolve(&outside).key().as_deref(), jiff::Timestamp::now()).unwrap();
        assert!(held.is_some(), "the prompt is held");
        let store = gruntas_harness::daemon::lists::Store::read(&d.dir(), jiff::Timestamp::now()).unwrap();
        assert!(store.lists().iter().all(|l| l.project != "local" && l.project != "(no project)"), "{:?}", store.lists());
        assert!(store.lists().iter().any(|l| l.project == project::NOT_A_REPO));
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
        s.git(&repo, &["remote", "set-url", "origin", "https://github.com/trip1/new"]);
        assert_eq!(d.list("s1", "b").unwrap(), "github.com/trip1/new", "a list write resolves again");
        // Activity asks for the next sweep's read: the status follows.
        gruntas_harness::hook::send(&d.socket(), "/", "test", Activity::Active { session_id: "s1".into() }).unwrap();
        d.status_project("s1", Some("github.com/trip1/new"));
    }
}

/// PJ03 — Name, alias and rename projects.
mod pj03 {
    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_every_d10_step_has_a_golden_test_including_both_error_lines() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_two_repos_named_app_get_app_and_parent_app_and_an_explicit_colliding_alias_is_refused_naming_the_holder() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_personal_rename_keeps_lists_and_rules_shows_the_notice_once_and_a_second_machine_on_the_old_url_resolves_with_doctor_printing_set_url() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_list_filed_under_github_work_trip1_gruntas_before_this_build_shows_under_gruntas_and_keeps_its_id() {
        unimplemented!("PJ03");
    }

    #[test]
    #[ignore = "pending PJ03: Name, alias and rename projects"]
    fn pj03_a_rolled_back_project_record_on_the_stand_in_is_refused_and_never_un_renames() {
        unimplemented!("PJ03");
    }
}

/// PJ04 — See a project whole: gruntas projects, gruntas project, gruntas_projects.
mod pj04 {
    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_projects_and_project_render_from_two_machines_records_on_the_stand_in_each_marked_as_last_reported() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_a_project_argument_goes_through_the_d10_resolver_and_an_unknown_one_gets_the_close_match_error() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_gruntas_projects_returns_the_overview_and_with_project_the_page_and_its_json_matches_json() {
        unimplemented!("PJ04");
    }

    #[test]
    #[ignore = "pending PJ04: See a project whole: gruntas projects, gruntas project, gruntas_projects"]
    fn pj04_golden_overview_a_page_with_a_blocked_task_and_an_open_decision_and_a_local_project() {
        unimplemented!("PJ04");
    }
}

/// PJ05 — Default to the project you're in, and add the project activity feed.
mod pj05 {
    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_inside_a_repo_status_and_lists_show_only_that_project_with_the_hint_and_all_or_outside_a_repo_show_everything() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_gruntas_lists_from_a_session_in_a_repo_defaults_to_its_project_and_gruntas_status_and_gruntas_changes_do_not() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_project_activity_since_1d_prints_that_projects_changes_only_and_gruntas_changes_project_filters_alike() {
        unimplemented!("PJ05");
    }

    #[test]
    #[ignore = "pending PJ05: Default to the project you're in, and add the project activity feed"]
    fn pj05_golden_tests_for_each_default_and_the_header_line() {
        unimplemented!("PJ05");
    }
}

/// PJ06 — Record each project's day in the ledger, and find sessions by project.
mod pj06 {
    // Two daemons' publishers (`status_store::Publisher`, as `boards::tick`
    // runs it, writing their ledger from a days source) against one
    // stand-in, read back as `status_store::read` reads every machine's
    // records, and summed into the strip (`sync::ledger::strip`). The CLI's
    // `gruntas sessions --project` test lives with the CLI:
    // `crates/gruntas/tests/sessions_project.rs`.

    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::device_chain::{Chain, Change, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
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
    const ORIGIN: &str = "github.com/trip1/gruntas";
    const TODAY: &str = "2026-12-12";

    /// A days source a test sets: today, and this machine's days.
    #[derive(Clone, Default)]
    struct Days(Arc<Mutex<(String, Vec<Day>)>>);

    impl Days {
        fn set(&self, today: &str, days: Vec<Day>) {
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

    fn day(project: Option<&str>, day: &str, turns: u32, minutes: u32) -> Day {
        Day { project: project.map(str::to_string), day: day.into(), activity: Activity { sessions: 1, turns, active_minutes: minutes }, cost: Vec::new() }
    }

    struct Daemon {
        a: Announcer,
        publisher: Publisher,
        days: Days,
        name: &'static str,
        /// When its publisher ticks next: each tick a ledger interval on.
        at: Instant,
    }

    impl Daemon {
        /// One tick of its publisher, the ledger due.
        fn publish(&mut self) {
            self.at += ledger::EVERY + Duration::from_secs(1);
            let b = Board { device: self.a.device.to_string(), published_at: jiff::Timestamp::now().to_string(), sessions: Vec::new(), tasks: Vec::new(), load_history: Vec::new() };
            self.publisher.publish(&b, &self.a, self.at).unwrap();
        }

        /// Every machine's ledger as this one reads it, through its cache.
        fn read(&self, cache: &Path) -> Reading {
            let r = status_store::Reader { api: &self.a.api, keys: &self.a.keys, chain: &self.a.chain, cache: Some(&cache.join(format!("{}-{}", self.name, status_store::CACHE_FILE))) };
            status_store::read(&r).unwrap()
        }
    }

    struct Person {
        registry: gruntas_devregistry::Running,
        alpha: Daemon,
        bravo: Daemon,
        cache: PathBuf,
    }

    impl Drop for Person {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.cache);
        }
    }

    /// The stand-in, and alpha and bravo on the person's device list.
    fn person(test: &str) -> Person {
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", registry.url());
        let keys = |name: &str| (DeviceKey::generate(), SigningKey::generate(), format!("krowk_sk_pj06#{name}"));
        let ((ad, asg, ak), (bd, bsg, bk)) = (keys("alpha"), keys("bravo"));
        let subject = |d: &DeviceKey, s: &SigningKey, name: &str| Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: d.public(), signing: s.public() };
        let client = |d: &DeviceKey, s: &SigningKey, key: &str| Client::new(&url, key).signed_by(DeviceSigner::new(d.id(), SigningKey::from_secret(&s.secret_bytes()[..]).unwrap()).shared());
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let (chain, start) = Chain::start(subject(&ad, &asg, "alpha"), &asg, None, T0).unwrap();
        client(&ad, &asg, &ak).init_device_list(&ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(ad.id().to_string(), hex(&start.newest.wrap_to(&ad.public()).unwrap()))], start_over: false }).unwrap();
        let (chain, added) = chain.batch(&start.newest, vec![Change::Add(subject(&bd, &bsg, "bravo"))], ad.id(), &asg, T0 + 1).unwrap();
        client(&ad, &asg, &ak).append_device_list(&ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(bd.id().to_string(), hex(&added.newest.wrap_to(&bd.public()).unwrap()))], start_over: false }).unwrap();
        client(&bd, &bsg, &bk).claim_key_device().unwrap();
        let daemon = |d: &DeviceKey, s: &SigningKey, key: &str, name: &'static str| {
            let days = Days::default();
            Daemon {
                a: Announcer { api: Arc::new(client(d, s, key)), keys: UserKeys::new(added.newest.clone(), []).unwrap(), chain: chain.clone(), device: d.id() },
                publisher: Publisher::signed_by(s).with_ledger(Box::new(days.clone())),
                days,
                name,
                at: Instant::now(),
            }
        };
        let cache = std::env::temp_dir().join(format!("gruntas-pj06-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::create_dir_all(&cache).unwrap();
        Person { alpha: daemon(&ad, &asg, &ak, "alpha"), bravo: daemon(&bd, &bsg, &bk, "bravo"), registry, cache }
    }

    impl Person {
        fn name(&self, device: &str) -> String {
            [&self.alpha, &self.bravo].iter().find(|d| d.a.device.to_string() == device).map_or_else(|| device.to_string(), |d| d.name.to_string())
        }

        /// The stand-in's own endpoint, `line` a request line.
        fn raw(&self, line: &str) -> serde_json::Value {
            let mut conn = std::net::TcpStream::connect(self.registry.url().trim_start_matches("http://")).unwrap();
            write!(conn, "{line} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let mut answer = String::new();
            conn.read_to_string(&mut answer).unwrap();
            let (head, body) = answer.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200"), "{answer}");
            serde_json::from_str(body).unwrap()
        }

        /// The ids of the live ledger records the stand-in holds, by device.
        fn ledger_ids(&self, device: &Daemon) -> Vec<String> {
            let all = self.raw("GET /_state_store");
            all["records"].as_array().unwrap().iter().filter(|r| r["kind"] == "ledger" && r["device"].as_str().unwrap().eq_ignore_ascii_case(&device.a.device.to_string()) && r["sealed"].as_str().is_some_and(|s| !s.is_empty())).map(|r| r["id"].as_str().unwrap().to_string()).collect()
        }
    }

    fn of_day<'a>(reading: &'a Reading, day: &str) -> Vec<&'a Reported> {
        reading.ledger.iter().filter(|r| r.record.day == day).collect()
    }

    #[test]
    fn pj06_two_machines_sessions_in_one_project_make_two_ledger_records_a_day_and_the_strip_sums_them_each_as_last_reported() {
        let mut p = person("two");
        p.alpha.days.set(TODAY, vec![day(Some(ORIGIN), TODAY, 3, 30), day(Some(ORIGIN), "2026-12-10", 5, 60)]);
        p.bravo.days.set(TODAY, vec![day(Some(ORIGIN), TODAY, 1, 10), day(None, TODAY, 2, 7)]);
        p.alpha.publish();
        p.bravo.publish();

        let reading = p.alpha.read(&p.cache);
        let today: Vec<&Reported> = of_day(&reading, TODAY).into_iter().filter(|r| r.record.project != LedgerProject::Unattributed).collect();
        let mut devices: Vec<String> = today.iter().map(|r| p.name(&r.record.device)).collect();
        devices.sort();
        assert_eq!(devices, ["alpha", "bravo"], "one record per machine for the day: {:?}", reading.ledger);
        let project = today[0].record.project;
        assert_eq!(today[1].record.project, project, "both machines count it under the one project id");
        let records: Vec<_> = reading.ledger.iter().map(|r| r.record.clone()).collect();
        let strip = ledger::strip(&records, &project, TODAY);
        assert_eq!((strip.minutes, strip.turns), ([0, 0, 0, 0, 60, 0, 40], [0, 0, 0, 0, 5, 0, 4]), "summed across machines; bravo's unattributed day apart");
        let now = jiff::Timestamp::now();
        assert!(strip.line(now).ends_with("  last 7 days · last active just now"), "{}", strip.line(now));
        let reported = strip.reported_text(|d| p.name(d), now);
        assert!(reported.starts_with("as last reported: ") && reported.contains("alpha just now") && reported.contains("bravo just now"), "{reported}");
        assert_eq!(ledger::strip(&records, &LedgerProject::Unattributed, TODAY).turns[6], 2, "what no project claims is unattributed");

        // Nothing changed: nothing is written again.
        let before = p.raw("GET /_state_store");
        p.alpha.publish();
        assert_eq!(p.raw("GET /_state_store")["records"], before["records"], "an unchanged day is not rewritten");

        // A new price rewrites the cost part; the activity, and when it was
        // reported, stay as they were.
        std::thread::sleep(Duration::from_millis(1100));
        let mut priced = day(Some(ORIGIN), TODAY, 3, 30);
        priced.cost = vec![gruntas_client::store::ledger::Cost { account: "anthropic".into(), model: "claude-x".into(), input_tokens: 10, output_tokens: 1, cache_read_tokens: 0, cache_write_tokens: 0, usd_micros: 42 }];
        p.alpha.days.set(TODAY, vec![priced, day(Some(ORIGIN), "2026-12-10", 5, 60)]);
        p.alpha.publish();
        let again = p.bravo.read(&p.cache);
        let alpha_today = |r: &Reading| of_day(r, TODAY).into_iter().find(|x| p.name(&x.record.device) == "alpha" && x.record.project == project).unwrap().record.clone();
        let (was, now_) = (alpha_today(&reading), alpha_today(&again));
        assert_eq!((now_.cost.len(), now_.written_at.as_str()), (1, was.written_at.as_str()), "rewritten for its cost, reported when its activity was");
    }

    #[test]
    fn pj06_a_session_spanning_midnight_counts_each_turn_on_its_start_day() {
        let mut p = person("midnight");
        // A session store as the importer leaves it: one session in the
        // repository, its turns' messages carrying the transcript's times.
        let home = p.cache.join("home");
        let repo = home.join("code/gruntas");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/config"), format!("[remote \"origin\"]\n\turl = https://{ORIGIN}.git\n")).unwrap();
        let env = |k: &str| if k == "HOME" { home.display().to_string() } else { String::new() };
        let conn = gruntas_store::open(&env).unwrap();
        let at = |turn: i64, foreign: &str, t: &str| gruntas_store::Message { role: gruntas_store::Role::Assistant, provider: "anthropic".into(), model: "claude-x".into(), foreign_id: foreign.into(), usage: String::new(), raw_json: Some(format!(r#"{{"timestamp":"{t}"}}"#)), turn_seq: Some(turn), parts: Vec::new() };
        let thread = gruntas_store::Thread {
            worktree: gruntas_store::Worktree { path: repo.display().to_string(), vcs: "git".into(), name: "gruntas".into() },
            session: gruntas_store::Session { title: "late night".into(), provider: "anthropic".into(), harness: "claude".into(), ..Default::default() },
            binding: gruntas_store::Binding { provider: "claude".into(), harness: "claude".into(), foreign_session_id: "night".into(), ..Default::default() },
            turns: (0..3).map(|_| gruntas_store::Turn { status: "done".into(), cost_input: 100, ..Default::default() }).collect(),
            messages: vec![at(0, "a", "2026-12-11T23:41:00Z"), at(0, "b", "2026-12-11T23:44:59Z"), at(1, "c", "2026-12-11T23:58:00Z"), at(1, "d", "2026-12-12T00:02:00Z"), at(2, "e", "2026-12-12T00:20:00Z")],
            ..Default::default()
        };
        gruntas_store::Writer::new(&conn).ingest(&thread).unwrap();
        let turns = gruntas_store::ledger_turns(&conn, 0).unwrap();
        let days = ledger::days(&turns, |t| ledger::project_of(&t.common_dir, &t.worktree_path), |_, _, _| None, TODAY);
        p.alpha.days.set(TODAY, days);
        p.alpha.publish();

        let reading = p.bravo.read(&p.cache);
        let figures = |d: &str| of_day(&reading, d).iter().map(|r| r.record.activity).collect::<Vec<_>>();
        // The turn from 23:58 to 00:02 counts on the 11th, its minutes too.
        assert_eq!(figures("2026-12-11"), [Activity { sessions: 1, turns: 2, active_minutes: 4 + 5 }]);
        assert_eq!(figures(TODAY), [Activity { sessions: 1, turns: 1, active_minutes: 1 }], "the session counts on each day it started a turn");
        assert!(reading.ledger.iter().all(|r| r.record.project != LedgerProject::Unattributed), "its project, from the store's common directory");
    }

    #[test]
    fn pj06_records_older_than_90_days_are_deleted_by_their_writer() {
        let mut p = person("retention");
        let old = "2026-09-01";
        p.alpha.days.set(old, vec![day(Some(ORIGIN), old, 2, 20)]);
        p.bravo.days.set(old, vec![day(Some(ORIGIN), old, 4, 40)]);
        p.alpha.publish();
        p.bravo.publish();
        assert_eq!((p.ledger_ids(&p.alpha).len(), p.ledger_ids(&p.bravo).len()), (1, 1));

        // 90 days on, the record is kept; a day later, its writer removes it.
        p.alpha.days.set("2026-11-30", vec![day(Some(ORIGIN), "2026-11-30", 1, 1)]);
        p.alpha.publish();
        assert_eq!(p.ledger_ids(&p.alpha).len(), 2, "90 days old: kept");
        p.alpha.days.set("2026-12-01", Vec::new());
        p.alpha.publish();
        assert_eq!(p.ledger_ids(&p.alpha).len(), 1, "91 days old: removed by its writer");
        assert_eq!(p.ledger_ids(&p.bravo).len(), 1, "never another machine's: bravo removes its own");
        let reading = p.alpha.read(&p.cache);
        assert!(of_day(&reading, old).iter().all(|r| p.name(&r.record.device) == "bravo"), "{:?}", reading.ledger);
    }

    #[test]
    fn pj06_a_stale_ledger_on_the_stand_in_shows_the_older_figure_as_last_reported_never_an_invented_one() {
        let mut p = person("stale");
        p.raw("POST /_state_store/hostile?act=record");
        p.alpha.days.set(TODAY, vec![day(Some(ORIGIN), TODAY, 4, 20)]);
        p.alpha.publish();
        let first = p.bravo.read(&p.cache);
        let v1_at = of_day(&first, TODAY)[0].record.written_at.clone();
        std::thread::sleep(Duration::from_millis(1100));
        p.alpha.days.set(TODAY, vec![day(Some(ORIGIN), TODAY, 9, 45)]);
        p.alpha.publish();
        let fresh = p.bravo.read(&p.cache);
        let seen = of_day(&fresh, TODAY);
        assert_eq!((seen.len(), seen[0].record.activity.turns), (1, 9));
        let v2_at = seen[0].record.written_at.clone();
        assert!(v2_at > v1_at);

        // The stand-in serves the first version again.
        let id = p.ledger_ids(&p.alpha).pop().unwrap();
        p.raw(&format!("POST /_state_store/hostile?act=serve&id={id}&index=0"));
        // bravo, which read the newer one, refuses the stale one against
        // its pin and keeps the newer, as last reported then.
        let held = p.bravo.read(&p.cache);
        let shown = of_day(&held, TODAY);
        assert_eq!((shown.len(), shown[0].record.activity.turns, shown[0].record.written_at.as_str()), (1, 9, v2_at.as_str()));
        let said: Vec<&String> = held.notes.iter().chain(held.machines.iter().flat_map(|m| &m.reports)).collect();
        assert!(said.iter().any(|n| n.contains("a ledger record was refused") && n.contains("served version 1 of a record this device has seen at version 2")), "said: {said:?}");
        // A reader that never saw the newer one shows the older figure,
        // marked with the older time it was reported at: never a sum, never
        // a figure no machine wrote.
        let other = p.cache.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let stale = p.bravo.read(&other);
        let shown = of_day(&stale, TODAY);
        assert_eq!((shown.len(), shown[0].record.activity.turns, shown[0].record.written_at.as_str()), (1, 4, v1_at.as_str()));
        let records: Vec<_> = stale.ledger.iter().map(|r| r.record.clone()).collect();
        let strip = ledger::strip(&records, &shown[0].record.project, TODAY);
        assert_eq!(strip.turns[6], 4);
        assert_eq!(strip.machines[0].reported_at, v1_at.parse::<jiff::Timestamp>().unwrap(), "as last reported: at the older time");
    }
}

/// PJ07 — Group repos into one project without it feeling like a chore.
mod pj07 {
    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_add_repo_then_remove_repo_leaves_every_list_id_unchanged() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_same_key_lists_in_two_grouped_repos_render_as_one_row_with_two_repo_lines() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_a_session_working_in_a_second_repo_produces_a_suggestion_and_ignore_suppresses_it_for_good() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_an_agents_proposal_is_a_decision_answering_yes_applies_it_and_no_mcp_tool_applies_it_directly() {
        unimplemented!("PJ07");
    }

    #[test]
    #[ignore = "pending PJ07: Group repos into one project without it feeling like a chore"]
    fn pj07_a_session_in_packages_web_of_a_pnpm_workspace_shows_the_label_web() {
        unimplemented!("PJ07");
    }
}

/// PJ08 — Attach a cluster to a project and place work by it.
mod pj08 {
    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_setting_and_clearing_the_cluster_round_trips_through_the_record_and_shows_in_projects_and_project() {
        unimplemented!("PJ08");
    }

    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_two_projects_can_attach_the_same_cluster() {
        unimplemented!("PJ08");
    }

    #[test]
    #[ignore = "pending PJ08: Attach a cluster to a project and place work by it"]
    fn pj08_on_beats_the_committed_config_which_beats_the_projects_cluster_which_beats_unpinned_and_the_line_names_the_projects_cluster() {
        unimplemented!("PJ08");
    }
}

/// PJ09 — Share a project with its workspace.
mod pj09 {
    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_two_people_two_homes_an_admin_shares_and_the_member_sees_lists_decisions_status_lines_and_the_strip_and_no_transcript() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_a_members_share_lands_as_a_request_an_admin_approves_in_one_step() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_a_second_share_of_one_origin_is_refused_already_shared_as_and_a_registry_injected_unsigned_share_is_refused() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_free_a_second_shared_project_is_refused_with_the_upgrade_line() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_the_notice_shows_once_per_machine_and_publish_off_keeps_that_machines_work_personal() {
        unimplemented!("PJ09");
    }

    #[test]
    #[ignore = "pending PJ09: Share a project with its workspace"]
    fn pj09_list_ids_after_sharing_are_project_scoped_and_no_personal_copy_of_an_unfinished_list_remains() {
        unimplemented!("PJ09");
    }
}

/// PJ10 — Restrict a project to a cluster, and remove people from it.
mod pj10 {
    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_restricted_to_a_named_cluster_a_member_outside_sees_the_name_not_the_content_and_gets_the_hint() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_removing_a_person_rotates_the_key_their_machines_stop_publishing_and_new_records_are_unreadable_to_them() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_project_leave_stops_locally_at_once_and_the_admins_next_device_signs_the_removal() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_adding_a_non_reader_moves_their_unfinished_lists_for_that_repo_into_the_project() {
        unimplemented!("PJ10");
    }

    #[test]
    #[ignore = "pending PJ10: Restrict a project to a cluster, and remove people from it"]
    fn pj10_a_withheld_removal_entry_is_bounded_by_the_staleness_rule_and_an_injected_unsigned_reader_is_refused() {
        unimplemented!("PJ10");
    }
}

/// PJ11 — Prove projects end to end against a hostile registry.
mod pj11 {
    #[test]
    #[ignore = "pending PJ11: Prove projects end to end against a hostile registry"]
    fn pj11_the_end_to_end_suite_passes_on_the_stand_in() {
        unimplemented!("PJ11");
    }

    #[test]
    #[ignore = "pending PJ11: Prove projects end to end against a hostile registry"]
    fn pj11_every_hostile_case_is_refused_or_shown_as_last_reported() {
        unimplemented!("PJ11");
    }
}
