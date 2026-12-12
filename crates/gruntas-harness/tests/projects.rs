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
    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_two_machines_sessions_in_one_project_make_two_ledger_records_a_day_and_the_strip_sums_them_each_as_last_reported() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_a_session_spanning_midnight_counts_each_turn_on_its_start_day() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_records_older_than_90_days_are_deleted_by_their_writer() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_sessions_project_gruntas_lists_sessions_from_every_worktree_including_ones_from_before_this_build() {
        unimplemented!("PJ06");
    }

    #[test]
    #[ignore = "pending PJ06: Record each project's day in the ledger, and find sessions by project"]
    fn pj06_a_stale_ledger_on_the_stand_in_shows_the_older_figure_as_last_reported_never_an_invented_one() {
        unimplemented!("PJ06");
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

/// PJ09 — Share a project with its workspace. Two people with two homes
/// each on one stand-in registry: Maya owns the workspace (desk, laptop),
/// Dana is a member (laptop, rig).
mod pj09 {
    use gruntas_api::state::{Hint, Kind as WireKind, Put};
    use gruntas_api::sync::ListPost;
    use gruntas_api::Client;
    use gruntas_client::device_chain::{Chain, Change as DeviceChange, Kind, Subject};
    use gruntas_client::e2e::{hex, DeviceKey, DeviceSigner, SigningKey};
    use gruntas_client::store::fold::ListRecord;
    use gruntas_client::pairing::PairingCode;
    use gruntas_client::people_list::{Change, PeopleList, Share, Signer, SignedEntry, WRAPPED_KEYS_LEN};
    use gruntas_client::status::{Field, Message, Task, TaskMetadata, TaskState, TaskStatus};
    use gruntas_client::store::ledger::Activity;
    use gruntas_client::store::session::SessionRecord;
    use gruntas_client::store::{self, Kind as StoreKind};
    use gruntas_client::user_key::{UserKey, UserKeys};
    use gruntas_harness::sync::people::{self, Me, State, Timing};
    use gruntas_harness::sync::project_share::{self as share, Opener, Prefs, ProjectStore, Scopes, Shared, Target, Workspace};
    use gruntas_harness::sync::shared_lists::{self, Keys};
    use serde_json::json;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    const T: u64 = 1_790_000_000;
    const APP: &str = "github.com/acme/app";
    const WEB: &str = "github.com/acme/web";
    const NAME: &str = "Acme";

    fn fast() -> Timing {
        Timing { poll: Duration::from_millis(20), wait: Duration::from_secs(20) }
    }

    fn target(origin: &str) -> Target {
        let alias = origin.rsplit('/').next().unwrap().to_owned();
        Target { origin: origin.into(), name: alias.clone(), alias }
    }

    /// One machine of a person.
    struct Device {
        api: Client,
        device: DeviceKey,
        signing: SigningKey,
        token: String,
        name: &'static str,
        home: PathBuf,
    }

    struct Who {
        chain: Chain,
        newest: UserKey,
        keys: UserKeys,
        user: String,
        name: String,
        email: String,
        devices: Vec<Device>,
    }

    fn copy(s: &SigningKey) -> SigningKey {
        SigningKey::from_secret(&*s.secret_bytes()).unwrap()
    }

    fn signed(url: &str, token: &str, d: &DeviceKey, s: &SigningKey) -> Client {
        Client::new(url, token).signed_by(DeviceSigner::new(d.id(), copy(s)).shared())
    }

    impl Who {
        fn me(&self, i: usize) -> Me<'_> {
            let d = &self.devices[i];
            Me { api: &d.api, chain: &self.chain, epoch: 1, device: d.device.id(), signing: &d.signing, keys: &self.keys, user: self.user.clone(), name: self.name.clone(), home: &d.home }
        }

        /// Machine `i`'s handle on the person's own lists.
        fn personal(&self, url: &str, i: usize) -> Arc<shared_lists::Shared> {
            let d = &self.devices[i];
            let k = Keys { api: Arc::new(signed(url, &d.token, &d.device, &d.signing)), device: d.device.id(), signing: copy(&d.signing), keys: UserKeys::new(self.newest.clone(), []).unwrap(), chain: self.chain.clone() };
            Arc::new(shared_lists::Shared::connect(k).unwrap())
        }

        /// What machine `i`'s process opens its shared projects with.
        fn opener(&self, url: &str, ws: &str, i: usize) -> Opener {
            let d = &self.devices[i];
            Opener {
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
        fn workspace(&self, ws: &str, i: usize) -> Workspace {
            share::read(&self.me(i), &self.devices[i].device, ws).unwrap()
        }

        fn share(&self, ws: &str, i: usize, origin: &str) -> Result<Shared, people::Refused> {
            share::share(&self.me(i), &self.devices[i].device, ws, NAME, &target(origin), T + 100)
        }
    }

    fn subject(name: &str, d: &DeviceKey, s: &SigningKey) -> Subject {
        Subject { kind: Kind::Device, name: name.into(), os: "linux".into(), device: d.public(), signing: s.public() }
    }

    /// A person with machines `names`, their key on plan `plan` (`free`,
    /// `business` or "" for Pro).
    fn person(url: &str, root: &std::path::Path, name: &str, plan: &str, names: &[&'static str]) -> Who {
        let keys: Vec<(DeviceKey, SigningKey)> = names.iter().map(|_| (DeviceKey::generate(), SigningKey::generate())).collect();
        let token = |m: &str| format!("krowk_sk_pj09{plan}{name}#{m}");
        let (chain, start) = Chain::start(subject(names[0], &keys[0].0, &keys[0].1), &keys[0].1, None, T).unwrap();
        let entries = |b: &[gruntas_client::device_chain::SignedEntry]| b.iter().map(|e| (hex(&e.bytes), hex(&e.signatures_bytes()))).collect();
        let first = signed(url, &token(names[0]), &keys[0].0, &keys[0].1);
        let init = ListPost { entries: entries(&start.entries), links: Vec::new(), wraps: vec![(keys[0].0.id().to_string(), hex(&start.newest.wrap_to(&keys[0].0.public()).unwrap()))], start_over: false };
        first.init_device_list(&init).unwrap();
        let (mut chain, mut newest) = (chain, start.newest.clone());
        for (i, n) in names.iter().enumerate().skip(1) {
            let (next, added) = chain.batch(&newest, vec![DeviceChange::Add(subject(n, &keys[i].0, &keys[i].1))], keys[0].0.id(), &keys[0].1, T + i as u64).unwrap();
            let post = ListPost { entries: entries(&added.entries), links: Vec::new(), wraps: vec![(keys[i].0.id().to_string(), hex(&added.newest.wrap_to(&keys[i].0.public()).unwrap()))], start_over: false };
            first.append_device_list(&post).unwrap();
            signed(url, &token(n), &keys[i].0, &keys[i].1).claim_key_device().unwrap();
            (chain, newest) = (next, added.newest);
        }
        let key = first.verify_key().unwrap();
        let devices = names
            .iter()
            .zip(keys)
            .map(|(n, (d, s))| {
                let home = root.join(format!("{name}-{n}"));
                std::fs::create_dir_all(&home).unwrap();
                Device { api: signed(url, &token(n), &d, &s), token: token(n), device: d, signing: s, name: n, home }
            })
            .collect();
        Who { chain, keys: UserKeys::new(newest.clone(), []).unwrap(), newest, user: key.user_id, name: name.into(), email: key.email, devices }
    }

    struct World {
        _registry: gruntas_devregistry::Running,
        url: String,
        ws: String,
        maya: Who,
        dana: Who,
        root: PathBuf,
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Maya's workspace on `plan`, with Dana in it: both pin its list on
    /// every machine.
    fn world(test: &str, plan: &str) -> World {
        world_with(test, plan, |_| {})
    }

    /// `world`, with `first` run once Maya's list starts, before Dana joins.
    fn world_with(test: &str, plan: &str, first: impl FnOnce(&World)) -> World {
        let registry = gruntas_devregistry::start(TcpListener::bind("127.0.0.1:0").unwrap(), gruntas_devregistry::Config::default()).unwrap();
        let url = format!("{}/v1", registry.url());
        let root = std::env::temp_dir().join(format!("gruntas-pj09-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let maya = person(&url, &root, "maya", plan, &["desk", "laptop"]);
        let dana = person(&url, &root, "dana", plan, &["laptop", "rig"]);
        let ws = maya.devices[0].api.verify_key().unwrap().workspace;
        maya.devices[0].api.invite_member(&ws, &dana.email).unwrap();
        let w = World { _registry: registry, url, ws, maya, dana, root };
        assert!(matches!(people::open(&w.maya.me(0), &w.ws, "owner", T).unwrap(), State::Pinned(_)));
        first(&w);
        let member = w.maya.devices[0].api.members(&w.ws).unwrap().into_iter().find(|m| m.user_id == w.dana.user).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::scope(|s| {
            let admin = s.spawn(|| people::invite(&w.maya.me(0), &w.ws, &member, |c| tx.send(c.to_string()).unwrap(), &fast(), T + 10));
            let code = PairingCode::parse(&rx.recv().unwrap()).unwrap();
            people::join(&w.dana.me(0), code, None, &fast()).unwrap();
            admin.join().unwrap().unwrap();
        });
        for (who, i) in [(&w.maya, 1), (&w.dana, 1)] {
            assert!(matches!(people::read(&who.me(i), &w.ws).unwrap(), State::Pinned(_)));
        }
        w
    }

    /// An unfinished list (or a finished one) of `origin` with an open
    /// decision.
    fn list(origin: &str, key: &str, state: &str) -> ListRecord {
        let at = "2026-12-04T08:00:00Z";
        serde_json::from_value(json!({
            "list": {"project": origin, "key": key, "title": format!("Ship {key}"), "state": state, "holder": {"session": "0190f3c2-0000-7000-8000-000000000001", "since": at}, "tasks": [], "createdAt": at, "updatedAt": at},
            "decisions": [{"id": "d-1", "key": "key-d-1", "project": origin, "list": key, "question": "Which cache?", "options": [{"id": "a", "label": "central"}, {"id": "b", "label": "per machine"}], "reversible": true, "openedBy": "0190f3c2-0000-7000-8000-0000000000aa", "openedAt": at, "state": "open"}],
        }))
        .unwrap()
    }

    /// `record` put in the person's own store through `personal`: its id.
    fn put_personal(api: &Client, personal: &shared_lists::Shared, record: &ListRecord) -> gruntas_client::store::RecordId {
        put_personal_over(api, personal, record, 0)
    }

    /// `record` put in the person's own store over a tombstone at `gone`.
    fn put_personal_over(api: &Client, personal: &shared_lists::Shared, record: &ListRecord, gone: u64) -> gruntas_client::store::RecordId {
        let ids = personal.ids();
        let id = ids.list(&ids.canonical_project(&record.list.project), &record.list.key);
        let previous = (gone > 0).then_some(&[][..]);
        let sealed = store::seal(&store::Write { kind: StoreKind::List, id, version: gone + 1, previous, body: &serde_json::to_vec(record).unwrap() }, &personal.writer()).unwrap();
        api.put_state_record(&Put { id: &id.to_string(), kind: WireKind::List, version: gone + 1, replaces: gone, hint: Hint::NeedsYou, sealed: &sealed.bytes }).unwrap();
        id
    }

    /// A session's status as its publisher writes it: a summary, a
    /// transcript-like history, a cost-bearing extension.
    fn session(device: &Device, origin: &str, id: &str) -> SessionRecord {
        let now = "2026-12-04T09:00:00Z".to_owned();
        let mut task = Task { id: id.into(), status: TaskStatus { state: TaskState::Working, message: Some(Message::text("m-1", "migrating the cache")), timestamp: now.clone() }, history: vec![Message::text("m-0", "a private transcript line")], metadata: TaskMetadata::default() };
        task.metadata.gruntas.project = Some(Field::harness(origin.to_owned()));
        task.metadata.gruntas.machine = Some(Field::harness(device.name.to_owned()));
        task.metadata.gruntas.branch = Some(Field::harness("cache".to_owned()));
        SessionRecord { device: device.device.id().to_string(), published_at: now, task }
    }

    fn project(w: &Workspace, origin: &str) -> share::Project {
        w.find(origin).unwrap_or_else(|| panic!("{origin} is not shared"))
    }

    #[test]
    fn pj09_two_people_two_homes_an_admin_shares_and_the_member_sees_lists_decisions_status_lines_and_the_strip_and_no_transcript() {
        let w = world("sees", "");
        let Shared::Shared { project: id, readers } = w.maya.share(&w.ws, 0, APP).unwrap() else { panic!("an admin's share is made, not asked") };
        assert_eq!(readers, 2);
        // Maya's laptop writes: a list with an open decision, its status
        // line (with a history the readers never get), and its day.
        let mw = w.maya.workspace(&w.ws, 1);
        let p = project(&mw, APP);
        assert_eq!(p.id, id);
        let ms = ProjectStore::open(&w.maya.me(1), &mw, &p);
        ms.put_list(&list(APP, "cache", "working")).unwrap();
        ms.put_status(&session(&w.maya.devices[1], APP, "0190f3c2-0000-7000-8000-000000000001")).unwrap();
        ms.put_activity(&id, "2026-12-04", "2026-12-04T09:00:00Z", Activity { sessions: 1, turns: 7, active_minutes: 42 }).unwrap();
        // Both of Dana's homes read it all.
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            assert_eq!(dw.ring.len(), 1, "Dana's {} holds the workspace key", w.dana.devices[i].name);
            let v = ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, APP)).view().unwrap();
            assert!(v.refused.is_empty(), "{:?}", v.refused);
            let record = v.record.expect("the project's record");
            assert_eq!((record.alias.as_str(), record.repos[0].origins[0].as_str()), ("app", APP));
            assert_eq!(v.lists.len(), 1);
            assert_eq!(v.lists[0].record.list.key, "cache");
            assert_eq!(v.lists[0].record.decisions[0].question, "Which cache?", "the decision is read");
            assert_eq!(v.status.len(), 1);
            let line = &v.status[0];
            assert_eq!(line.machine, "laptop");
            assert_eq!(line.record.task.status.message.as_ref().unwrap().summary(), "migrating the cache");
            assert!(line.record.task.history.is_empty(), "no transcript reaches a reader");
            assert_eq!(line.record.task.metadata.gruntas.branch.as_ref().unwrap().value, "cache");
            assert_eq!(v.activity.len(), 1);
            assert_eq!(v.activity[0].part.activity, Activity { sessions: 1, turns: 7, active_minutes: 42 });
        }
        // Nothing but those kinds is in the project's store.
        let raw = ms.client().state_feed(0, Duration::ZERO).unwrap();
        assert!(raw.records.iter().all(|r| matches!(r.kind, WireKind::Project | WireKind::List | WireKind::Session | WireKind::Ledger)), "{:?}", raw.records.iter().map(|r| r.kind).collect::<Vec<_>>());
        // The registry only ever holds the project's records sealed.
        assert!(raw.records.iter().all(|r| !String::from_utf8_lossy(&r.sealed).contains("transcript") && !String::from_utf8_lossy(&r.sealed).contains("cache")));
    }

    #[test]
    fn pj09_a_person_who_joins_after_the_share_is_wrapped_the_key_by_an_admins_machine() {
        let w = world_with("late", "", |w| {
            w.maya.share(&w.ws, 0, APP).unwrap();
        });
        assert!(w.dana.workspace(&w.ws, 0).ring.is_empty(), "nothing is wrapped to Dana yet");
        // Maya's laptop's process opens its shared projects: it wraps the
        // key to whoever it hasn't, once.
        let mw = w.maya.workspace(&w.ws, 1);
        assert_eq!(share::wrap_missing(&w.maya.me(1), &mw).0, 2, "Dana, and Maya's own list as the laptop sees it");
        assert_eq!(share::wrap_missing(&w.maya.me(1), &mw).0, 0, "once");
        for i in 0..2 {
            let dw = w.dana.workspace(&w.ws, i);
            assert_eq!(dw.ring.len(), 1);
            let v = ProjectStore::open(&w.dana.me(i), &dw, &project(&dw, APP)).view().unwrap();
            assert_eq!(v.record.unwrap().alias, "app");
        }
        // A member's machine wraps nothing.
        let dw = w.dana.workspace(&w.ws, 0);
        assert_eq!(share::wrap_missing(&w.dana.me(0), &dw).0, 0);
    }

    #[test]
    fn pj09_a_members_share_lands_as_a_request_an_admin_approves_in_one_step() {
        let w = world("request", "");
        let Shared::Requested { id } = w.dana.share(&w.ws, 0, APP).unwrap() else { panic!("a member's share is a request") };
        assert!(w.dana.workspace(&w.ws, 0).find(APP).is_none(), "nothing is shared yet");
        let open = share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws).unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!((open[0].id.as_str(), open[0].target.origin.as_str(), open[0].target.alias.as_str()), (id.as_str(), APP, "app"));
        // A request is sealed to the admins' machines: a member's does not
        // open it.
        assert!(share::requests(&w.dana.me(1), &w.dana.devices[1].device, &w.ws).unwrap().is_empty());
        // One step: the admin's yes is the share.
        let (r, done) = share::approve(&w.maya.me(0), &w.maya.devices[0].device, &w.ws, NAME, &id, T + 200).unwrap();
        assert_eq!(r.target.origin, APP);
        assert!(matches!(done, Shared::Shared { readers: 2, .. }));
        assert!(share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws).unwrap().is_empty(), "the request is answered");
        let dw = w.dana.workspace(&w.ws, 1);
        let v = ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, APP)).view().unwrap();
        assert_eq!(v.record.unwrap().alias, "app");
    }

    fn by(who: &Who, i: usize) -> Signer {
        Signer { root: who.chain.root(), device_seq: who.chain.head().seq, device: who.devices[i].device.id() }
    }

    /// The stand-in, playing a hostile registry, puts `e` at the end of
    /// the workspace's list unverified.
    fn inject(url: &str, ws: &str, e: &SignedEntry) {
        let addr = url.trim_start_matches("http://").trim_end_matches("/v1");
        let body = format!(r#"{{"bytes":"{}","signature":"{}"}}"#, hex(&e.bytes), hex(&e.signature));
        let mut conn = std::net::TcpStream::connect(addr).unwrap();
        write!(conn, "POST /_people_list/inject?ws={ws} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut answer = String::new();
        conn.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    }

    fn pinned(s: State) -> PeopleList {
        match s {
            State::Pinned(l) => l,
            other => panic!("not pinned: {other:?}"),
        }
    }

    #[test]
    fn pj09_a_second_share_of_one_origin_is_refused_already_shared_as_and_a_registry_injected_unsigned_share_is_refused() {
        let w = world("twice", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        // Again, from another machine and under another name: refused.
        let mut again = target(APP);
        again.alias = "app2".into();
        let refused = share::share(&w.maya.me(1), &w.maya.devices[1].device, &w.ws, NAME, &again, T + 300).unwrap_err();
        assert_eq!((refused.code, refused.message.as_str()), ("already_shared", "already shared as app"));
        let refused = w.dana.share(&w.ws, 0, APP).unwrap_err();
        assert_eq!(refused.message, "already shared as app", "a member's request is refused alike");
        // The same origin spelt as a remote URL is the same origin.
        for spelt in ["https://github.com/acme/app.git", "git@github.com:acme/app.git", "GitHub.com/acme/app"] {
            let refused = share::share(&w.maya.me(0), &w.maya.devices[0].device, &w.ws, NAME, &Target { origin: spelt.into(), ..target(APP) }, T + 300).unwrap_err();
            assert_eq!(refused.code, "already_shared", "{spelt}");
        }
        // A project record a member writes is no name for the project.
        let dw = w.dana.workspace(&w.ws, 0);
        let dp = project(&dw, APP);
        let ds = ProjectStore::open(&w.dana.me(0), &dw, &dp);
        let mut forged = ds.view().unwrap().record.unwrap();
        forged.alias = "mine".into();
        ds.put_record(&forged).unwrap();
        let v = ProjectStore::open(&w.maya.me(0), &w.maya.workspace(&w.ws, 0), &dp).view().unwrap();
        assert!(v.record.is_none() && v.refused.len() == 1, "{:?}", v.refused);
        assert_eq!(w.maya.workspace(&w.ws, 0).projects().len(), 1);
        // The registry injects a share Dana's machine signed: no admin's.
        let dw = w.dana.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = Share { project: [0x5a; 32], generation: 1, keys: [7; WRAPPED_KEYS_LEN], tags: vec![dw.tag(WEB).unwrap()] };
        let e = l.next_entry(Change::Share(forged.clone()), by(&w.dana, 0), T + 400).sign(&w.dana.devices[0].signing).unwrap();
        // The registry's own write path refuses it, as the clients do.
        assert_eq!(w.dana.devices[0].api.append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])]).unwrap_err().code(), "people_list_refused");
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.maya, 1), (&w.dana, 0), (&w.dana, 1)] {
            let r = people::read(&who.me(i), &w.ws).unwrap_err();
            assert_eq!(r.code, "people_list_refused", "{r}");
            assert!(share::read(&who.me(i), &who.devices[i].device, &w.ws).is_err(), "no machine reads a share no admin signed");
        }
    }

    #[test]
    fn pj09_a_share_claiming_an_admin_with_another_key_is_refused() {
        let w = world("claimed", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let dw = w.dana.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.dana.me(0), &w.ws).unwrap());
        let forged = Share { project: [0x5b; 32], generation: 1, keys: [7; WRAPPED_KEYS_LEN], tags: vec![dw.tag(WEB).unwrap()] };
        let e = l.next_entry(Change::Share(forged), by(&w.maya, 0), T + 400).sign(&w.dana.devices[0].signing).unwrap();
        inject(&w.url, &w.ws, &e);
        for (who, i) in [(&w.maya, 0), (&w.dana, 1)] {
            assert_eq!(people::read(&who.me(i), &w.ws).unwrap_err().code, "people_list_refused");
        }
    }

    #[test]
    fn pj09_free_a_second_shared_project_is_refused_with_the_upgrade_line() {
        let w = world("free", "free");
        assert!(matches!(w.maya.share(&w.ws, 0, APP).unwrap(), Shared::Shared { .. }), "Free shares one");
        let said = w.maya.devices[0].api.shared_projects(&w.ws).unwrap();
        assert_eq!((said.plan.as_str(), said.projects.len()), ("free", 1));
        let refused = w.maya.share(&w.ws, 1, WEB).unwrap_err();
        assert_eq!(refused.code, "upgrade");
        assert_eq!(refused.message, share::upgrade_line(NAME));
        assert_eq!(refused.message, "Acme is on Free, which shares one project — share more on Pro: gruntas billing");
        assert_eq!(w.maya.workspace(&w.ws, 0).projects().len(), 1, "nothing more was signed");
        // The registry holds the gate itself, for a client that skips it.
        let mw = w.maya.workspace(&w.ws, 0);
        let l = pinned(people::read(&w.maya.me(0), &w.ws).unwrap());
        let second = Share { project: [0x5c; 32], generation: 1, keys: [7; WRAPPED_KEYS_LEN], tags: vec![mw.tag(WEB).unwrap()] };
        let e = l.next_entry(Change::Share(second), by(&w.maya, 0), T + 500).sign(&w.maya.devices[0].signing).unwrap();
        let refused = w.maya.devices[0].api.append_people(&w.ws, &[(&e.bytes[..], &e.signature[..])]).unwrap_err();
        assert_eq!(refused.code(), gruntas_api::projects::NEED_PRO);
        // A member's request on Free past its one is refused before it is
        // filed.
        assert_eq!(w.dana.share(&w.ws, 0, WEB).unwrap_err().code, "upgrade");
        assert!(share::requests(&w.maya.me(0), &w.maya.devices[0].device, &w.ws).unwrap().is_empty());
    }

    #[test]
    fn pj09_the_notice_shows_once_per_machine_and_publish_off_keeps_that_machines_work_personal() {
        let w = world("notice", "");
        w.maya.share(&w.ws, 0, APP).unwrap();
        let sid = "0190f3c2-0000-7000-8000-000000000002";
        // Dana's laptop publishes: the notice queues the first time only.
        let laptop = Scopes::open(&w.dana.opener(&w.url, &w.ws, 0), &w.dana.personal(&w.url, 0));
        assert_eq!(laptop.scoped.len(), 1);
        laptop.mirror(&session(&w.dana.devices[0], APP, sid)).unwrap();
        let home = &w.dana.devices[0].home;
        assert_eq!(share::take_notices(home), vec![share::notice_line("app", NAME, 1)]);
        assert_eq!(share::take_notices(home), Vec::<String>::new(), "shown once");
        laptop.mirror(&session(&w.dana.devices[0], APP, sid)).unwrap();
        assert!(share::take_notices(home).is_empty(), "never queued again on this machine");
        assert_eq!(share::notice_line("app", NAME, 1), "app is shared with Acme: your agents' status here is visible to 1 person. Keep this machine's work private: gruntas project publish off");
        // A session elsewhere is no project's.
        laptop.mirror(&session(&w.dana.devices[0], WEB, "0190f3c2-0000-7000-8000-000000000009")).unwrap();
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
        assert!(laptop.find(APP).is_none(), "bound to another workspace here");
        prefs.here.clear();
        prefs.set_publishing(&id, false);
        prefs.save(home).unwrap();
        assert!(laptop.find(APP).is_none(), "publish off holds in a running process");
        prefs.set_publishing(&id, true);
        prefs.save(home).unwrap();
        let rig = Scopes::open(&w.dana.opener(&w.url, &w.ws, 1), &w.dana.personal(&w.url, 1));
        assert!(rig.scoped.is_empty() && rig.find(APP).is_none(), "the rig writes nothing to the project");
        rig.mirror(&session(&w.dana.devices[1], APP, "0190f3c2-0000-7000-8000-000000000003")).unwrap();
        assert!(share::take_notices(rig_home).is_empty());
        let mw = w.maya.workspace(&w.ws, 0);
        let v = ProjectStore::open(&w.maya.me(0), &mw, &project(&mw, APP)).view().unwrap();
        let machines: Vec<_> = v.status.iter().map(|s| (s.who.as_str(), s.machine.as_str())).collect();
        assert_eq!(machines.len(), 1, "{machines:?}");
        assert_eq!(machines[0].1, "laptop", "the laptop's line alone: the rig's stayed personal");
        assert!(share::take_notices(&w.maya.devices[0].home).is_empty(), "a machine that wrote nothing has no notice");
    }

    #[test]
    fn pj09_list_ids_after_sharing_are_project_scoped_and_no_personal_copy_of_an_unfinished_list_remains() {
        let w = world("ids", "");
        let personal = w.maya.personal(&w.url, 0);
        let personal_id = put_personal(&w.maya.devices[0].api, &personal, &list(APP, "cache", "working"));
        put_personal(&w.maya.devices[0].api, &personal, &list(APP, "done", "completed"));
        put_personal(&w.maya.devices[0].api, &personal, &list(WEB, "other", "working"));
        assert_eq!(personal.lists(None).unwrap().len(), 3);
        w.maya.share(&w.ws, 0, APP).unwrap();
        let mw = w.maya.workspace(&w.ws, 0);
        let p = project(&mw, APP);
        let store = ProjectStore::open(&w.maya.me(0), &mw, &p);
        assert_eq!(share::adopt(&mw, &p, &store, &personal).unwrap(), 1, "the one unfinished list of the project moves");
        assert_eq!(share::adopt(&mw, &p, &store, &personal).unwrap(), 0, "and only once");
        let left: Vec<_> = personal.lists(None).unwrap().into_iter().map(|h| (h.record.list.project, h.record.list.key)).collect();
        assert!(!left.iter().any(|(_, k)| k == "cache"), "no personal copy of the unfinished list remains: {left:?}");
        assert!(left.contains(&(APP.to_owned(), "done".to_owned())) && left.contains(&(WEB.to_owned(), "other".to_owned())), "finished and other projects' lists stay personal: {left:?}");
        // The list's id is the project-scoped one, which Dana derives too.
        let scoped = store.ids().list(&store.ids().canonical_project(APP), "cache");
        assert_ne!(scoped, personal_id);
        let dw = w.dana.workspace(&w.ws, 1);
        let ds = ProjectStore::open(&w.dana.me(1), &dw, &project(&dw, APP));
        assert_eq!(ds.ids().list(&ds.ids().canonical_project(APP), "cache"), scoped);
        let v = ds.view().unwrap();
        assert_eq!(v.lists.len(), 1);
        assert_eq!(v.lists[0].record.list.key, "cache");
        let feed = ds.client().state_feed(0, Duration::ZERO).unwrap();
        assert!(feed.records.iter().any(|r| r.kind == WireKind::List && r.id == scoped.to_string()));
        // Removed from the project (a tombstone), then made again while
        // this machine kept it personal: it moves again over the tombstone.
        let held = store.client().state_feed(0, Duration::ZERO).unwrap().records.into_iter().find(|r| r.id == scoped.to_string()).unwrap();
        store.client().remove_state_record(&scoped.to_string(), held.version).unwrap();
        let mine = personal.lists(None).unwrap().len();
        // The personal copy's tombstone: the version after the one removed.
        let gone = 2;
        let _ = personal_id;
        put_personal_over(&w.maya.devices[0].api, &personal, &list(APP, "cache", "working"), gone);
        assert_eq!(personal.lists(None).unwrap().len(), mine + 1);
        assert_eq!(share::adopt(&mw, &p, &store, &personal).unwrap(), 1, "moved over the tombstone");
        assert_eq!(personal.lists(None).unwrap().len(), mine);
        // Dana's own list of that name stays personal: Maya's is never
        // written over.
        let dana_personal = w.dana.personal(&w.url, 1);
        put_personal(&w.dana.devices[1].api, &dana_personal, &list(APP, "cache", "working"));
        assert_eq!(share::adopt(&dw, &project(&dw, APP), &ds, &dana_personal).unwrap(), 0);
        assert_eq!(dana_personal.lists(None).unwrap().len(), 1);
        assert_eq!(ds.view().unwrap().lists[0].who, "maya");
        // The project-scoped list handle reads it under that id.
        let (keys, ids, chains) = ds.list_keys(&w.dana.chain);
        let lists = shared_lists::Shared::for_project(keys, w.dana.user.clone(), ids, w.dana.personal(&w.url, 1), chains);
        let held = lists.lists(None).unwrap();
        assert_eq!(held.iter().map(|h| h.id).collect::<Vec<_>>(), vec![scoped]);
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
