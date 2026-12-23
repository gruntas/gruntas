//! What this machine can run, as short tags (FL12): its OS and processor,
//! and the tools a task may need that only some machines have — Xcode, an
//! NVIDIA GPU, Docker, a browser, the Android tools. The daemon finds them
//! at start and every `EVERY`, and announces them, so a task names what it
//! needs (`gruntas_delegate`'s `needs`, FL13) and never which machine.
//!
//! Each probe is quick: a command it runs is given `PROBE_WAIT` and then
//! killed, and one that is missing, fails or times out gives no tag and no
//! error.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Every tag a machine may announce, and a task may need.
pub const TAGS: [&str; 11] = [
    "macos", "linux", "windows", "arm64", "amd64", "xcode", "cuda", "gpu", "docker", "browser",
    "android",
];

/// How long a probe's command may take before it counts as absent.
pub const PROBE_WAIT: Duration = Duration::from_secs(2);

/// How often the daemon finds them again.
pub const EVERY: Duration = Duration::from_secs(60 * 60);

/// What the probes look at: the machine itself, or a test's.
pub trait Probe {
    /// `std::env::consts::OS` and `ARCH`.
    fn os(&self) -> &str;
    fn arch(&self) -> &str;
    /// Whether `argv` runs and exits 0 within `PROBE_WAIT`, its output, as
    /// text, when it does.
    fn run(&self, argv: &[&str]) -> Option<String>;
    /// Whether a program of that name is on the `PATH`.
    fn on_path(&self, name: &str) -> bool;
    fn exists(&self, path: &Path) -> bool;
    fn env(&self, name: &str) -> Option<String>;
    fn home(&self) -> Option<PathBuf>;
}

/// The tag for an architecture as Rust names it: `arm64`, `amd64`.
fn arch_tag(arch: &str) -> Option<&'static str> {
    match arch {
        "aarch64" | "arm64" => Some("arm64"),
        "x86_64" | "amd64" => Some("amd64"),
        _ => None,
    }
}

/// The browsers a task can drive, by their program names.
const BROWSERS: [&str; 6] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "microsoft-edge",
];

/// The tags `p` finds, in `TAGS`' order.
pub fn detect(p: &dyn Probe) -> Vec<String> {
    let mut tags: Vec<&str> = Vec::new();
    let os = p.os();
    if ["macos", "linux", "windows"].contains(&os) {
        tags.push(os);
    }
    if let Some(a) = arch_tag(p.arch()) {
        tags.push(a);
    }
    let home = p.home();
    if os == "macos" && p.run(&["xcodebuild", "-version"]).is_some() {
        tags.push("xcode");
    }
    let cuda = p.on_path("nvidia-smi")
        && p.run(&["nvidia-smi", "-L"])
            .is_some_and(|out| out.lines().any(|l| l.starts_with("GPU ")));
    if cuda {
        tags.push("cuda");
    }
    // Every Mac has one; Linux lists its cards under DRM.
    let gpu = cuda
        || os == "macos"
        || (os == "linux"
            && (0..4).any(|n| p.exists(Path::new(&format!("/sys/class/drm/card{n}")))));
    if gpu {
        tags.push("gpu");
    }
    if p.on_path("docker")
        && p.run(&["docker", "info", "--format", "{{.ServerVersion}}"])
            .is_some()
    {
        tags.push("docker");
    }
    let playwright = home.as_ref().map(|h| {
        if os == "macos" {
            h.join("Library/Caches/ms-playwright")
        } else {
            h.join(".cache/ms-playwright")
        }
    });
    let browser = BROWSERS.iter().any(|b| p.on_path(b))
        || (os == "macos" && p.exists(Path::new("/Applications/Google Chrome.app")))
        || playwright.is_some_and(|d| p.exists(&d));
    if browser {
        tags.push("browser");
    }
    let sdk = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(|v| p.env(v))
        .map(PathBuf::from)
        .chain(home.iter().map(|h| {
            if os == "macos" {
                h.join("Library/Android/sdk")
            } else {
                h.join("Android/Sdk")
            }
        }))
        .any(|d| p.exists(&d));
    if p.on_path("adb") || sdk {
        tags.push("android");
    }
    tags.into_iter().map(str::to_string).collect()
}

/// The tags of `needs` gruntas does not know, if any: refused with the list
/// of those it does (FL13).
pub fn unknown(needs: &[String]) -> Option<String> {
    let bad: Vec<&str> = needs
        .iter()
        .map(String::as_str)
        .filter(|n| !TAGS.contains(n))
        .collect();
    (!bad.is_empty()).then(|| {
        format!(
            "gruntas knows no {}: needs takes {}",
            bad.join(", "),
            TAGS.join(", ")
        )
    })
}

/// This machine, as the probes see it.
pub struct System;

impl Probe for System {
    fn os(&self) -> &str {
        std::env::consts::OS
    }
    fn arch(&self) -> &str {
        std::env::consts::ARCH
    }
    fn run(&self, argv: &[&str]) -> Option<String> {
        let (program, args) = argv.split_first()?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let began = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => {
                    let mut out = String::new();
                    use std::io::Read;
                    child
                        .stdout
                        .take()?
                        .take(64 * 1024)
                        .read_to_string(&mut out)
                        .ok()?;
                    return Some(out);
                }
                Ok(Some(_)) | Err(_) => return None,
                Ok(None) if began.elapsed() >= PROBE_WAIT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
    fn on_path(&self, name: &str) -> bool {
        std::env::var_os("PATH")
            .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(name).is_file()))
    }
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }
    fn home(&self) -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// This machine's tags, found once and again every `EVERY`, for a process
/// that places tasks: none are read before the first look ends.
pub fn here() -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    /// When they were found, and what.
    type Found = Option<(Instant, Vec<String>)>;
    static FOUND: OnceLock<Mutex<Found>> = OnceLock::new();
    let found = FOUND.get_or_init(Mutex::default);
    let mut f = found.lock().unwrap_or_else(|e| e.into_inner());
    match &*f {
        Some((at, tags)) if at.elapsed() < EVERY => tags.clone(),
        _ => {
            let tags = detect(&System);
            *f = Some((Instant::now(), tags.clone()));
            tags
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// A machine as a test has it: what runs, and with what output.
    #[derive(Default)]
    struct Fake {
        os: &'static str,
        arch: &'static str,
        runs: HashMap<&'static str, String>,
        path: HashSet<&'static str>,
        files: HashSet<PathBuf>,
        env: HashMap<&'static str, String>,
    }

    impl Probe for Fake {
        fn os(&self) -> &str {
            self.os
        }
        fn arch(&self) -> &str {
            self.arch
        }
        fn run(&self, argv: &[&str]) -> Option<String> {
            self.runs.get(argv[0]).cloned()
        }
        fn on_path(&self, name: &str) -> bool {
            self.path.contains(name)
        }
        fn exists(&self, path: &Path) -> bool {
            self.files.contains(path)
        }
        fn env(&self, name: &str) -> Option<String> {
            self.env.get(name).cloned()
        }
        fn home(&self) -> Option<PathBuf> {
            Some("/home/ada".into())
        }
    }

    /// FL12: a Mac with Xcode says xcode and macos; without Xcode, no xcode.
    #[test]
    fn fl12_a_mac_with_xcode_says_xcode_and_macos() {
        let mac = Fake {
            os: "macos",
            arch: "aarch64",
            runs: HashMap::from([("xcodebuild", "Xcode 26.1\nBuild version 17B55\n".into())]),
            ..Fake::default()
        };
        assert_eq!(detect(&mac), ["macos", "arm64", "xcode", "gpu"]);
        let bare = Fake {
            os: "macos",
            arch: "aarch64",
            ..Fake::default()
        };
        assert_eq!(detect(&bare), ["macos", "arm64", "gpu"]);
    }

    /// FL12: each tag on Linux, as its probe finds it.
    #[test]
    fn fl12_a_linux_box_finds_each_tool() {
        let mut runs = HashMap::from([
            (
                "nvidia-smi",
                "GPU 0: NVIDIA RTX 6000 (UUID: GPU-x)\n".to_string(),
            ),
            ("docker", "27.3.1\n".to_string()),
        ]);
        let box_ = Fake {
            os: "linux",
            arch: "x86_64",
            runs: runs.clone(),
            path: HashSet::from(["nvidia-smi", "docker", "chromium", "adb"]),
            ..Fake::default()
        };
        assert_eq!(
            detect(&box_),
            [
                "linux", "amd64", "cuda", "gpu", "docker", "browser", "android"
            ]
        );
        // A card under DRM is a GPU, and Playwright's cache a browser, an
        // SDK named by ANDROID_HOME the Android tools.
        runs.clear();
        let laptop = Fake {
            os: "linux",
            arch: "x86_64",
            files: HashSet::from([
                PathBuf::from("/sys/class/drm/card1"),
                PathBuf::from("/home/ada/.cache/ms-playwright"),
                PathBuf::from("/opt/sdk"),
            ]),
            env: HashMap::from([("ANDROID_HOME", "/opt/sdk".to_string())]),
            ..Fake::default()
        };
        assert_eq!(
            detect(&laptop),
            ["linux", "amd64", "gpu", "browser", "android"]
        );
    }

    /// FL12: a probe that times out, fails or is missing gives no tag and
    /// no error: nvidia-smi listing no GPU, docker on the PATH whose daemon
    /// does not answer.
    #[test]
    fn fl12_missing_or_failing_probes_give_no_tag() {
        let p = Fake {
            os: "linux",
            arch: "riscv64",
            runs: HashMap::from([("nvidia-smi", "No devices were found\n".into())]),
            path: HashSet::from(["nvidia-smi", "docker"]),
            ..Fake::default()
        };
        assert_eq!(detect(&p), ["linux"]);
        assert_eq!(System.run(&["gruntas-no-such-probe"]), None);
        let began = Instant::now();
        assert_eq!(
            System.run(&["sleep", "5"]),
            None,
            "killed at the probe's wait"
        );
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(System.run(&["sh", "-c", "exit 3"]), None);
        assert_eq!(
            System.run(&["sh", "-c", "echo ok"]).as_deref(),
            Some("ok\n")
        );
    }

    /// FL13: every tag detect gives is one a task may need, and an unknown
    /// one is refused listing those there are.
    #[test]
    fn fl13_an_unknown_need_is_refused_with_the_valid_tags() {
        assert_eq!(unknown(&["xcode".into(), "cuda".into()]), None);
        let why = unknown(&["xcode".into(), "tpu".into()]).unwrap();
        assert_eq!(
            why,
            "gruntas knows no tpu: needs takes macos, linux, windows, arm64, amd64, xcode, cuda, gpu, docker, browser, android"
        );
    }
}
