//! Capping a heavy command's memory on Linux (FL15), so a test suite that
//! leaks or forks too many workers is stopped as a whole at its cap,
//! rather than growing until the kernel's OOM killer takes the agent
//! session that ran it.
//!
//! Where the person's systemd user manager has the `memory` controller
//! delegated (cgroup v2's default under `user@.service` on Arch, Fedora and
//! Ubuntu), a heavy command gruntas runs goes in a transient user scope:
//! `systemd-run --user --scope` with `MemoryMax` at `cap` (75% of the
//! machine's memory, or `builds.maxMemory`), `MemorySwapMax=0` so it is
//! stopped rather than swapped, and `OOMPolicy=kill`, which stops the whole
//! scope at the first kill; with a person at the keyboard (FL14), a low
//! `CPUWeight` too. No root, no polkit, nothing installed: where the scope
//! cannot be had (macOS, Windows, a container, no user manager, no
//! delegation), the command runs as before, and `gruntas doctor` says why
//! (`unavailable`).

/// The share of the machine's memory a heavy command may take by default.
pub const SHARE: (u64, u64) = (3, 4);

/// A heavy command's cap: `max` when set, else `SHARE` of `total`.
pub fn cap(total: u64, max: Option<u64>) -> u64 {
    max.unwrap_or(total / SHARE.1 * SHARE.0)
}

/// `24G`, `512M`: a cap as the person reads it.
pub fn human(bytes: u64) -> String {
    const G: u64 = 1 << 30;
    const M: u64 = 1 << 20;
    if bytes >= G {
        format!("{}G", (bytes + G / 2) / G)
    } else {
        format!("{}M", bytes.div_ceil(M))
    }
}

/// `24G`, `512M`, `1.5T` or plain bytes, as `builds.maxMemory` is written:
/// bytes; none for anything else.
pub fn parse(s: &str) -> Option<u64> {
    let s = s.trim();
    let (n, unit) = match s.char_indices().last()? {
        (i, c) if c.is_ascii_alphabetic() => (&s[..i], c.to_ascii_uppercase()),
        _ => (s, 'B'),
    };
    let shift = match unit {
        'B' => 0,
        'K' => 10,
        'M' => 20,
        'G' => 30,
        'T' => 40,
        _ => return None,
    };
    let n: f64 = n
        .trim()
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite() && *n > 0.0)?;
    Some((n * (1u64 << shift) as f64) as u64)
}

/// The command line that runs `argv` in a transient user scope named
/// `unit`, capped at `bytes`, its CPU weight low when `attended`.
pub fn wrap(argv: &[String], bytes: u64, unit: &str, attended: bool) -> Vec<String> {
    let mut v: Vec<String> = ["systemd-run", "--user", "--scope", "--quiet"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.push(format!("--unit={unit}"));
    for p in [
        format!("MemoryMax={bytes}"),
        "MemorySwapMax=0".into(),
        "OOMPolicy=kill".into(),
    ] {
        v.extend(["-p".to_string(), p]);
    }
    if attended {
        v.extend(["-p".to_string(), "CPUWeight=1".to_string()]);
    }
    v.push("--".into());
    v.extend(argv.iter().cloned());
    v
}

/// Why a heavy command runs uncapped here: none where it is capped. From
/// what it reads (`Seen`), so each reason is tested.
pub fn why_not(seen: &Seen) -> Option<String> {
    if seen.os != "linux" {
        return Some("only Linux caps a heavy command's memory, with a systemd user scope".into());
    }
    if seen.container {
        return Some("gruntas runs in a container, whose own limits apply".into());
    }
    if !seen.unified {
        return Some("the cgroup v2 (unified) hierarchy is not mounted, so no memory controller can be delegated to you".into());
    }
    match &seen.user_controllers {
        None => Some("no systemd user manager runs for you (user@.service), so there is no scope to cap a command in".into()),
        Some(c) if !c.split_whitespace().any(|w| w == "memory") => Some("your systemd user manager has no memory controller delegated (user@.service Delegate=), so a scope cannot be capped".into()),
        Some(_) if !seen.systemd_run => Some("systemd-run is not on the PATH".into()),
        Some(_) => None,
    }
}

/// What `why_not` reads of the machine.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub os: &'static str,
    pub container: bool,
    /// `/sys/fs/cgroup/cgroup.controllers` exists.
    pub unified: bool,
    /// The user manager's `cgroup.controllers`, when it has a cgroup.
    pub user_controllers: Option<String>,
    pub systemd_run: bool,
}

/// What this machine shows `why_not`.
pub fn seen() -> Seen {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getuid cannot fail and touches no memory.
        let uid = unsafe { libc::getuid() };
        let path = format!(
            "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"
        );
        let on_path = |name: &str| {
            std::env::var_os("PATH")
                .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        };
        Seen {
            os: "linux",
            container: crate::sandbox::in_container(),
            unified: std::path::Path::new("/sys/fs/cgroup/cgroup.controllers").exists(),
            user_controllers: std::fs::read_to_string(path).ok(),
            systemd_run: on_path("systemd-run"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Seen {
            os: std::env::consts::OS,
            ..Seen::default()
        }
    }
}

/// Why heavy commands run uncapped on this machine, read once per process;
/// none where they are capped.
pub fn unavailable() -> Option<String> {
    static WHY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    WHY.get_or_init(|| why_not(&seen())).clone()
}

/// Whether the scope `unit` was stopped at its cap: its result as `systemctl
/// --user show -p Result --value` printed it.
pub fn stopped_at_cap(result: &str) -> bool {
    result.trim() == "oom-kill"
}

/// Whether the scope `unit`, its command over, was stopped at its cap; its
/// failed state cleared either way.
pub fn was_capped(unit: &str) -> bool {
    let unit = &format!("{unit}.scope");
    let out = std::process::Command::new("systemctl")
        .args(["--user", "show", "-p", "Result", "--value", unit])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "reset-failed", unit])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    out.is_ok_and(|o| stopped_at_cap(&String::from_utf8_lossy(&o.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FL15: the scope a heavy command runs in: capped, no swap, stopped
    /// whole at the first kill, its CPU weight low with a person at the
    /// keyboard.
    #[test]
    fn fl15_a_heavy_command_runs_in_a_capped_user_scope() {
        let argv = vec!["bash".to_string(), "-c".into(), "cargo test".into()];
        let w = wrap(&argv, 24 << 30, "gruntas-setup-1", false);
        assert_eq!(
            w.join(" "),
            "systemd-run --user --scope --quiet --unit=gruntas-setup-1 -p MemoryMax=25769803776 -p MemorySwapMax=0 -p OOMPolicy=kill -- bash -c cargo test"
        );
        assert!(
            wrap(&argv, 1 << 30, "u", true)
                .windows(2)
                .any(|p| p == ["-p", "CPUWeight=1"])
        );
        assert_eq!(
            (cap(32 << 30, None), cap(32 << 30, Some(8 << 30))),
            (24 << 30, 8 << 30)
        );
        assert_eq!(
            (human(24 << 30), human(512 << 20)),
            ("24G".to_string(), "512M".to_string())
        );
        assert_eq!(
            (
                parse("24G"),
                parse("512m"),
                parse("1.5G"),
                parse("1048576"),
                parse("lots"),
                parse("-1G")
            ),
            (
                Some(24 << 30),
                Some(512 << 20),
                Some(3 << 29),
                Some(1 << 20),
                None,
                None
            )
        );
        assert!(
            stopped_at_cap("oom-kill\n") && !stopped_at_cap("success\n") && !stopped_at_cap("")
        );
    }

    /// FL15: where the scope cannot be had, why, for `gruntas doctor`.
    #[test]
    fn fl15_without_delegation_commands_run_as_before_and_say_why() {
        let linux = Seen {
            os: "linux",
            container: false,
            unified: true,
            user_controllers: Some("cpu memory pids\n".into()),
            systemd_run: true,
        };
        assert_eq!(why_not(&linux), None);
        let not = |s: Seen| why_not(&s).unwrap();
        assert!(
            not(Seen {
                os: "macos",
                ..Seen::default()
            })
            .starts_with("only Linux")
        );
        assert!(
            not(Seen {
                container: true,
                ..linux.clone()
            })
            .contains("container")
        );
        assert!(
            not(Seen {
                unified: false,
                ..linux.clone()
            })
            .contains("cgroup v2")
        );
        assert!(
            not(Seen {
                user_controllers: None,
                ..linux.clone()
            })
            .contains("no systemd user manager")
        );
        assert!(
            not(Seen {
                user_controllers: Some("cpu pids".into()),
                ..linux.clone()
            })
            .contains("no memory controller delegated")
        );
        assert!(
            not(Seen {
                systemd_run: false,
                ..linux
            })
            .contains("systemd-run")
        );
        // This machine's reading, whatever it is, is no error.
        let _ = unavailable();
    }
}
