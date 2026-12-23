//! AU08: the plugins come from the signed release and move with the
//! binaries (R-AUP-16, D11), against fake harness CLIs that answer as the
//! real ones do for a GitHub, an npm and a local source, and record every
//! call (`tests/fixtures/plugins`).

use super::fixture::{self, Releases};
use gruntas_api::autoupgrade::release::{CHECKSUMS, METADATA, PluginBundles, SignedMetadata};
use gruntas_api::autoupgrade::state::{self, Binaries, Kept};
use gruntas_harness::plugins::{self, Here};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HARNESSES: [&str; 3] = ["claude", "codex", "pi"];

/// A machine: a release's `gruntas` in `bin`, a gruntas home, a user's
/// home, the fake harnesses in `harnesses` (with their state and logs),
/// and the fixture releases.
struct Machine {
    root: PathBuf,
    bin: PathBuf,
    home: PathBuf,
    harnesses: PathBuf,
    releases: Releases,
}

impl Machine {
    /// With each of `harnesses` installed, and release 2099.1.2's `gruntas`
    /// in its bin directory, its plugins published with it.
    fn new(name: &str, harnesses: &[&str]) -> Machine {
        let root = std::env::temp_dir().join(format!("gruntas-au08-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let m = Machine {
            bin: root.join("bin"),
            home: root.join("gruntas-home"),
            harnesses: root.join("harnesses"),
            releases: Releases::new(&root.join("releases")),
            root,
        };
        for d in [&m.bin, &m.harnesses, &m.root.join("user")] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Only the fakes and the few tools they call are on the PATH: this
        // machine's own may hold a real harness.
        let tools = m.root.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for tool in [
            "cat", "dirname", "grep", "mkdir", "mv", "rm", "sed", "touch",
        ] {
            let from = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| Path::new(d).join(tool))
                .find(|p| p.exists())
                .unwrap_or_else(|| panic!("no {tool}"));
            std::os::unix::fs::symlink(from, tools.join(tool)).unwrap();
        }
        for h in harnesses {
            std::os::unix::fs::symlink(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/plugins")
                    .join(h),
                m.harnesses.join(h),
            )
            .unwrap();
        }
        let exe = m.bin.join("gruntas");
        std::fs::write(&exe, fixture::stamped("2099.1.2")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The server is declined here, as setup off a terminal declines it
        // on a Linux with no service manager on the PATH: macOS always has
        // launchd, and setup would try a `launchctl` this PATH lacks and
        // leave a service file for `setup remove` to find.
        std::fs::create_dir_all(&m.home).unwrap();
        std::fs::write(
            m.home.join("config.json"),
            "{\"server\": {\"declined\": true}}\n",
        )
        .unwrap();
        m.publish("2099.1.2");
        m
    }

    /// Release `version`, with its plugin bundles' archive beside its
    /// binaries' and covered, with `release.json`, by its checksums.
    fn publish(&self, version: &str) {
        self.releases
            .publish(version, "2099-01-01T00:00:00Z", false, Vec::new());
        let at = self.releases.release_dir(version);
        let bundles = PluginBundles::named(version);
        std::fs::write(at.join(&bundles.archive), bundle(version)).unwrap();
        let metadata = SignedMetadata {
            version: version.into(),
            security: false,
            plugins: Some(bundles.clone()),
        };
        std::fs::write(at.join(METADATA), serde_json::to_vec(&metadata).unwrap()).unwrap();
        let sums: String = [
            fixture::archive_name(version),
            METADATA.into(),
            bundles.archive,
        ]
        .iter()
        .map(|n| {
            format!(
                "{}  {n}\n",
                fixture::sha256(&std::fs::read(at.join(n)).unwrap())
            )
        })
        .collect();
        std::fs::write(at.join(CHECKSUMS), sums).unwrap();
    }

    /// The environment the gruntas here runs in: the fakes first on the
    /// `PATH`, and the fixture releases in place of GitHub's.
    fn env(&self) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = vec![
            (
                "PATH".into(),
                format!(
                    "{}:{}",
                    self.harnesses.display(),
                    self.root.join("tools").display()
                ),
            ),
            ("HOME".into(), self.root.join("user").display().to_string()),
            ("GRUNTAS_HOME".into(), self.home.display().to_string()),
            ("GRUNTAS_NO_UPDATE_CHECK".into(), "1".into()),
            // Nobody to sign in to: setup's last step fails at once.
            ("GRUNTAS_API_URL".into(), "http://127.0.0.1:9".into()),
            ("GRUNTAS_TEST_SETUP_WAIT_SECS".into(), "1".into()),
        ];
        env.extend(
            self.releases
                .env()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v)),
        );
        env
    }

    /// `gruntas setup …` here, off a terminal: what it said.
    fn setup(&self, args: &[&str]) -> String {
        let out = Command::new(self.bin.join("gruntas"))
            .arg("setup")
            .args(args)
            .args(["--format", "human"])
            .env_clear()
            .envs(self.env())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }

    /// Every call a fake harness was given, `<harness> <args>`.
    fn calls(&self) -> Vec<String> {
        HARNESSES
            .iter()
            .flat_map(|h| {
                std::fs::read_to_string(self.harnesses.join(format!("{h}.log")))
                    .unwrap_or_default()
                    .lines()
                    .map(|l| format!("{h} {}", l.trim_start_matches("argv ")))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// The plugin calls that changed something: every one but a list (setup
    /// also asks each harness whether it is signed in).
    fn changes(&self) -> Vec<String> {
        let plugin = |c: &String| {
            c.starts_with("claude plugin ")
                || c.starts_with("codex plugin ")
                || ["pi install ", "pi update ", "pi remove "]
                    .iter()
                    .any(|p| c.starts_with(p))
        };
        self.calls()
            .into_iter()
            .filter(|c| plugin(c) && !c.ends_with(" list"))
            .collect()
    }

    /// The copy of the plugin harness `h` has installed: the version its
    /// source held when it last took it, `github` from GitHub, or none.
    fn copy(&self, h: &str) -> String {
        if h == "pi" {
            return std::fs::read_to_string(self.harnesses.join("pi-state/packages"))
                .unwrap_or_default()
                .trim()
                .to_string();
        }
        std::fs::read_to_string(self.harnesses.join(format!("{h}-state/installed")))
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    /// Each harness with the plugin from GitHub or npm, as before this
    /// build.
    fn took_it_from_github_and_npm(&self) {
        for h in ["claude", "codex"] {
            std::fs::create_dir_all(self.harnesses.join(format!("{h}-state"))).unwrap();
            std::fs::write(
                self.harnesses.join(format!("{h}-state/marketplace")),
                "gruntas/gruntas",
            )
            .unwrap();
            std::fs::write(
                self.harnesses.join(format!("{h}-state/installed")),
                "github\n",
            )
            .unwrap();
        }
        std::fs::create_dir_all(self.harnesses.join("pi-state")).unwrap();
        std::fs::write(
            self.harnesses.join("pi-state/packages"),
            "npm:@gruntas/pi\n",
        )
        .unwrap();
    }

    /// The bundle's stable path for harness bundle `b`.
    fn local(&self, b: &str) -> String {
        plugins::current(&self.home)
            .canonicalize()
            .unwrap()
            .join(b)
            .display()
            .to_string()
    }

    /// Asserts that no call fetched from GitHub or npm: none named the
    /// GitHub marketplace, nor an npm package but to remove it, nor asked
    /// a Git marketplace to upgrade.
    fn fetched_nothing(&self) {
        for c in self.calls() {
            assert!(!c.contains("gruntas/gruntas"), "{c}");
            assert!(
                !c.contains("npm:") || c == "pi remove npm:@gruntas/pi",
                "{c}"
            );
            assert!(!c.contains("marketplace upgrade"), "{c}");
        }
    }

    fn drop_logs(&self) {
        for h in HARNESSES {
            let _ = std::fs::remove_file(self.harnesses.join(format!("{h}.log")));
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

// A plugin bundles' archive as a release carries one: each harness's
// bundle in its directory, saying the release's version.
use fixture::plugin_bundle as bundle;

/// R-AUP-16, D11: `gruntas setup` on a release build puts its release's
/// plugin bundles in place and adds each harness's plugin from them; on a
/// machine that took the plugin from GitHub or npm it switches each
/// harness to the local source once; a second run changes nothing. No call
/// fetches from GitHub or npm, and `gruntas setup remove` takes away only
/// what setup added. (`gruntas upgrade` runs the same step through
/// `plugins::refresh`, which `r_aup_16_plugins_swap_and_roll_back_with_the_binaries`
/// holds to switching once.)
#[test]
fn r_aup_16_setup_and_upgrade_switch_each_harness_to_the_local_source_once() {
    // A fresh machine: added from the local source.
    let m = Machine::new("fresh", &HARNESSES);
    let said = m.setup(&[]);
    for h in [
        "Claude Code   plugin added",
        "Codex         plugin added",
        "pi            plugin added",
    ] {
        assert!(said.contains(h), "{said}");
    }
    assert_eq!(plugins::placed(&m.home).as_deref(), Some("2099.1.2"));
    assert_eq!(
        m.changes(),
        [
            format!("claude plugin marketplace add {}", m.local("claude-code")),
            "claude plugin install gruntas@gruntas".into(),
            "codex plugin marketplace remove gruntas".into(),
            format!("codex plugin marketplace add {}", m.local("codex")),
            "codex plugin add gruntas@gruntas".into(),
            format!("pi install {}", m.local("pi")),
        ]
    );
    assert_eq!(
        [m.copy("claude"), m.copy("codex"), m.copy("pi")],
        ["2099.1.2".to_string(), "2099.1.2".into(), m.local("pi")]
    );
    m.fetched_nothing();
    let before = m.changes().len();
    let said = m.setup(&[]);
    assert_eq!(said.matches("plugin current").count(), 3, "{said}");
    assert_eq!(m.changes().len(), before, "a second run changes nothing");
    // Newer binaries put in place by hand (the installer run again): setup
    // puts their release's bundles in place and updates each harness's copy.
    m.publish("2099.1.3");
    std::fs::write(m.bin.join("gruntas"), fixture::stamped("2099.1.3")).unwrap();
    m.drop_logs();
    let said = m.setup(&[]);
    assert_eq!(
        said.matches("plugin updated to this release").count(),
        3,
        "{said}"
    );
    assert_eq!(
        [m.copy("claude"), m.copy("codex")],
        ["2099.1.3", "2099.1.3"]
    );
    assert_eq!(
        m.changes(),
        [
            "claude plugin marketplace update gruntas",
            "claude plugin update gruntas@gruntas",
            "codex plugin add gruntas@gruntas",
            &format!("pi update {}", m.local("pi"))
        ]
    );
    assert_eq!(m.setup(&[]).matches("plugin current").count(), 3);
    // Removed: every plugin setup added, the local package by its path.
    let said = m.setup(&["remove"]);
    assert_eq!(said.matches("plugin removed").count(), 3, "{said}");
    assert!(
        m.changes()
            .contains(&format!("pi remove {}", m.local("pi")))
    );
    assert_eq!(
        [m.copy("claude"), m.copy("codex"), m.copy("pi")],
        ["", "", ""].map(String::from)
    );

    // A machine whose harnesses took the plugin from GitHub and npm before
    // this build: switched once, keeping each installed.
    let m = Machine::new("switch", &HARNESSES);
    m.took_it_from_github_and_npm();
    let said = m.setup(&[]);
    assert_eq!(
        said.matches("plugin now from this release").count(),
        3,
        "{said}"
    );
    assert_eq!(
        m.changes(),
        [
            format!("claude plugin marketplace add {}", m.local("claude-code")),
            "claude plugin marketplace update gruntas".into(),
            "claude plugin update gruntas@gruntas".into(),
            "codex plugin marketplace remove gruntas".into(),
            format!("codex plugin marketplace add {}", m.local("codex")),
            "codex plugin add gruntas@gruntas".into(),
            format!("pi install {}", m.local("pi")),
            "pi remove npm:@gruntas/pi".into(),
        ]
    );
    assert_eq!(
        [m.copy("claude"), m.copy("codex"), m.copy("pi")],
        ["2099.1.2".to_string(), "2099.1.2".into(), m.local("pi")]
    );
    let before = m.changes().len();
    let said = m.setup(&[]);
    assert_eq!(said.matches("plugin current").count(), 3, "{said}");
    assert_eq!(m.changes().len(), before, "switched once: {said}");
    m.fetched_nothing();
    // The person added these, not setup: remove leaves them.
    let said = m.setup(&["remove"]);
    assert!(!said.contains("plugin removed"), "{said}");
    assert!(
        said.contains("Setup installed nothing here that is still here to remove."),
        "{said}"
    );
    assert_eq!(m.copy("claude"), "2099.1.2");
    a_switch_left_halfway_is_finished();
}

/// Left halfway by an earlier run: Codex with its GitHub marketplace and
/// no plugin, or the plugin and no marketplace; pi with both packages. Each
/// is finished from the local source, never from GitHub or npm.
fn a_switch_left_halfway_is_finished() {
    for codex in [&["marketplace"][..], &["installed"]] {
        let m = Machine::new("halfway", &HARNESSES);
        m.took_it_from_github_and_npm();
        for f in ["marketplace", "installed"]
            .iter()
            .filter(|f| !codex.contains(f))
        {
            std::fs::remove_file(m.harnesses.join("codex-state").join(f)).unwrap();
        }
        // The local package as the earlier run installed it, by the path
        // setup resolves once the bundles are in place (on macOS the
        // temporary directory is under /var, a link to /private/var). They
        // are not yet: this run puts them back.
        let pi = m
            .root
            .canonicalize()
            .unwrap()
            .join(plugins::current(&m.home).strip_prefix(&m.root).unwrap())
            .join("pi");
        std::fs::write(
            m.harnesses.join("pi-state/packages"),
            format!("npm:@gruntas/pi\n{}\n", pi.display()),
        )
        .unwrap();
        let said = m.setup(&[]);
        let codex_said = if codex == ["marketplace"] {
            "Codex         plugin added"
        } else {
            "Codex         plugin now from this release"
        };
        assert!(said.contains(codex_said), "{said}");
        assert!(
            said.contains("pi            plugin now from this release"),
            "{said}"
        );
        assert_eq!(
            [m.copy("codex"), m.copy("pi")],
            ["2099.1.2".to_string(), m.local("pi")],
            "{said}"
        );
        assert_eq!(m.setup(&[]).matches("plugin current").count(), 3);
        m.fetched_nothing();
    }
}

/// The binary-state record beside `m`'s binaries with release `staged`
/// staged and `confirmed` last confirmed, each with its plugin bundles'
/// archive kept beside the binaries.
fn kept_releases(m: &Machine, staged: &str, confirmed: &str) -> (Kept, Kept) {
    let keep = |version: &str, path: &str| {
        let data = bundle(version);
        std::fs::write(m.bin.join(path), &data).unwrap();
        Kept {
            name: "plugins".into(),
            path: path.into(),
            sha256: fixture::sha256(&data),
            ..Kept::default()
        }
    };
    let (s, c) = (
        keep(staged, ".gruntas-plugins.staged-1"),
        keep(confirmed, ".gruntas-plugins.confirmed"),
    );
    state::modify(&m.bin, |st| {
        st.staged = Some(Binaries {
            version: staged.into(),
            plugins: Some(s.clone()),
            ..Binaries::default()
        });
        st.confirmed = Some(Binaries {
            version: confirmed.into(),
            plugins: Some(c.clone()),
            ..Binaries::default()
        });
        ((), true)
    })
    .unwrap();
    (s, c)
}

/// R-AUP-16, R-AUP-11, R-AUP-13: the swap's plugin step puts the staged
/// release's bundles in place and runs each harness's own update against
/// the local source; a rollback's puts the last confirmed ones back and
/// runs the updates again. A harness that still took the plugin from
/// GitHub or npm is switched on the way, and nothing is fetched from
/// either.
#[test]
fn r_aup_16_plugins_swap_and_roll_back_with_the_binaries() {
    let m = Machine::new("swap", &HARNESSES);
    m.took_it_from_github_and_npm();
    let (staged, confirmed) = kept_releases(&m, "2099.1.3", "2099.1.2");
    let env: Vec<(String, String)> = m.env();
    let lookup = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let here = Here {
        env: &lookup,
        note: &|_| {},
        on: None,
    };

    // The last confirmed release's bundles, as setup put them in place.
    plugins::place(&m.home, &m.bin, &confirmed, "2099.1.2")
        .unwrap()
        .keep();
    // The swap: the staged bundles in place, then each harness updated
    // (and the GitHub and npm ones switched).
    plugins::place(&m.home, &m.bin, &staged, "2099.1.3")
        .unwrap()
        .keep();
    let lines = plugins::refresh(&here, &m.home);
    assert_eq!(
        lines,
        [
            "Claude Code: plugin updated",
            "Codex: plugin updated · hooks approved",
            "pi: plugin updated"
        ]
    );
    assert_eq!(plugins::placed(&m.home).as_deref(), Some("2099.1.3"));
    assert_eq!(
        [m.copy("claude"), m.copy("codex")],
        ["2099.1.3", "2099.1.3"]
    );
    assert_eq!(m.copy("pi"), m.local("pi"));
    // R-T3-17: only the gruntas plugin's hook is trusted, by id: not
    // another plugin's or the person's own, which bear its name and command.
    let writes: Vec<String> = m
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("codex write "))
        .collect();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(writes[0].ends_with(r#""params":{"keyPath":"hooks.state","mergeStrategy":"upsert","value":{"gruntas":{"trusted_hash":"sha256:gruntas"}}}}"#), "{writes:?}");
    // Again on the local source now: each harness's own update.
    m.drop_logs();
    plugins::place(&m.home, &m.bin, &staged, "2099.1.3")
        .unwrap()
        .keep();
    assert_eq!(plugins::refresh(&here, &m.home).len(), 3);
    assert_eq!(
        m.changes(),
        [
            "claude plugin marketplace update gruntas",
            "claude plugin update gruntas@gruntas",
            "codex plugin add gruntas@gruntas",
            &format!("pi update {}", m.local("pi"))
        ]
    );

    // The rollback: the last confirmed bundles back, the updates again.
    m.drop_logs();
    plugins::place(&m.home, &m.bin, &confirmed, "2099.1.2")
        .unwrap()
        .keep();
    assert_eq!(
        plugins::refresh(&here, &m.home),
        [
            "Claude Code: plugin updated",
            "Codex: plugin updated · hooks approved",
            "pi: plugin updated"
        ]
    );
    assert_eq!(plugins::placed(&m.home).as_deref(), Some("2099.1.2"));
    assert_eq!(
        [m.copy("claude"), m.copy("codex")],
        ["2099.1.2", "2099.1.2"]
    );
    assert_eq!(m.changes().len(), 4);
    // A Codex that lists none of gruntas's hooks: the update stands, and
    // the line says to approve them in /hooks.
    std::fs::write(m.harnesses.join("codex.nohooks"), "").unwrap();
    assert_eq!(
        plugins::refresh(&here, &m.home)[1],
        "Codex: plugin updated · hooks not approved: type /hooks in Codex"
    );
    std::fs::remove_file(m.harnesses.join("codex.nohooks")).unwrap();

    // A swap that fails after the plugins were placed puts the earlier
    // bundles back.
    plugins::place(&m.home, &m.bin, &staged, "2099.1.3")
        .unwrap()
        .undo()
        .unwrap();
    assert_eq!(plugins::placed(&m.home).as_deref(), Some("2099.1.2"));
    m.fetched_nothing();
}

/// R-AUP-16: a harness that isn't installed is skipped, by setup and by
/// the swap; one whose CLI refuses the local source is reported, never
/// sent to GitHub or npm, and the bundles are swapped in all the same.
#[test]
fn r_aup_16_a_harness_not_installed_is_skipped() {
    let m = Machine::new("missing", &["claude", "codex"]);
    let said = m.setup(&[]);
    assert!(
        said.contains("Claude Code   plugin added") && said.contains("Codex         plugin added"),
        "{said}"
    );
    assert!(!said.contains("pi "), "{said}");
    assert!(!m.harnesses.join("pi.log").exists());

    let (staged, _) = kept_releases(&m, "2099.1.3", "2099.1.2");
    std::fs::write(m.harnesses.join("codex.refuse"), "").unwrap();
    let env = m.env();
    let lookup = |k: &str| {
        env.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let here = Here {
        env: &lookup,
        note: &|_| {},
        on: None,
    };
    plugins::place(&m.home, &m.bin, &staged, "2099.1.3")
        .unwrap()
        .keep();
    let lines = plugins::refresh(&here, &m.home);
    assert_eq!(
        lines,
        [
            "Claude Code: plugin updated",
            "Codex: plugin not updated: Error: this source is not supported. Try: codex plugin add gruntas@gruntas"
        ]
    );
    assert_eq!(
        plugins::placed(&m.home).as_deref(),
        Some("2099.1.3"),
        "the swap went ahead"
    );
    assert_eq!(m.copy("codex"), "2099.1.2", "Codex keeps the copy it had");
    m.fetched_nothing();
}
