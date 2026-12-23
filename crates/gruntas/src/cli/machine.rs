//! What this machine is called: on the workspace's device list, and on the
//! browser login that names it and the key that login mints. One rule for
//! both, in the lean build too, where `gruntas login` lives.

use super::Ctx;

/// `--name`, else GRUNTAS_DEVICE_NAME, else the clean name its host name
/// proposes (`proposed`, D4), which is what a person recognises it by — and
/// which the registry sees in the clear, so
/// either of the first two keeps it from going there. Control characters
/// are dropped: the name is printed on other machines' terminals.
/// `--name` is the sync commands' flag, so the lean build has none.
pub(super) fn name(ctx: &Ctx) -> String {
    #[cfg(feature = "harness")]
    let given = ctx.f.name.clone();
    #[cfg(not(feature = "harness"))]
    let given = String::new();
    let chosen = if given.is_empty() {
        ctx.env("GRUNTAS_DEVICE_NAME")
    } else {
        given
    };
    let name = if chosen.trim().is_empty() {
        let host = host_name();
        // The model only matters to a generic name: `sysctl` runs for none
        // other.
        let model = if generic(&bare(&host)) {
            mac_model()
        } else {
            None
        };
        let user = [ctx.env("USER"), ctx.env("LOGNAME")]
            .into_iter()
            .find(|u| !u.trim().is_empty())
            .unwrap_or_default();
        proposed(&host, &user, model.as_deref())
    } else {
        chosen
    };
    printable(&name)
}

/// Host names that say nothing of whose machine it is (Onboarding A's D4,
/// a closed list; core's `machine_names::GENERIC_HOST_*`, which the lean
/// build doesn't link): each a prefix, matched case aside once `.local` and
/// `.localdomain` are off. `localhost`, `ubuntu`, `debian` and
/// `raspberrypi` are whole names.
const GENERIC_PREFIXES: [&str; 5] = ["desktop-", "macbook-pro", "macbook-air", "imac", "mac-mini"];
const GENERIC_NAMES: [&str; 4] = ["localhost", "ubuntu", "debian", "raspberrypi"];
/// OS users that say nothing of whose machine it is: `gruntas` stands in.
const GENERIC_USERS: [&str; 5] = ["root", "ubuntu", "runner", "admin", "user"];

/// The name a joining machine proposes (D4), from its host name, its OS
/// user (`$USER`, else `$LOGNAME`; none is `gruntas`) and, on macOS, its model id (`hw.model`; `Some("")` when it can't
/// be read, none elsewhere). `.local` and `.localdomain` come off and it is
/// lowercased; a generic host name becomes `<user>-<form>`, the form from
/// the model id (`mbp`, `mba`, `imac`, `mini`, else `mac`) or `linux` off
/// macOS, and a generic or empty user is `gruntas`. The raw host name is
/// never what it shows. Pure: the clash suffix is the signer's.
pub(super) fn proposed(host: &str, user: &str, mac_model: Option<&str>) -> String {
    let bare = bare(host);
    if !generic(&bare) {
        return bare;
    }
    // As a handle: ASCII letters and digits, the rest `-` (the lean build
    // has no `machine_names::handle`).
    let user: String = user
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let user = user.trim_matches('-');
    let user = if user.is_empty() || GENERIC_USERS.contains(&user) {
        "gruntas"
    } else {
        user
    };
    let form = match mac_model {
        None => "linux",
        Some(m) if m.starts_with("MacBookPro") => "mbp",
        Some(m) if m.starts_with("MacBookAir") => "mba",
        Some(m) if m.starts_with("iMac") => "imac",
        Some(m) if m.starts_with("Macmini") => "mini",
        Some(_) => "mac",
    };
    format!("{user}-{form}")
}

/// `host` lowercased, `.local` or `.localdomain` off.
fn bare(host: &str) -> String {
    let lower = host.trim().to_lowercase();
    match lower.rsplit_once('.') {
        Some((head, "local" | "localdomain")) => head.to_string(),
        _ => lower,
    }
}

/// Whether a bare host name is on D4's closed generic list.
fn generic(bare: &str) -> bool {
    bare.is_empty()
        || GENERIC_NAMES.contains(&bare)
        || GENERIC_PREFIXES.iter().any(|p| bare.starts_with(p))
}

/// This Mac's model id (`MacBookPro18,1`): `Some("")` on a Mac that won't
/// say, none off macOS.
fn mac_model() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.model"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok();
    Some(
        out.filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default(),
    )
}

/// `s` without control characters: what a registry sends back is printed
/// here, and an escape sequence in a name must not reach the terminal.
pub(super) fn printable(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

pub(super) fn host_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length, and gethostname
        // writes at most that many bytes.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            let name = String::from_utf8_lossy(&buf[..end]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "gruntas device".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-ONB2-7, D4: the closed generic list becomes `<user>-<form>`, the
    /// form from the Mac's model id (else `mac`; `linux` elsewhere); `.local`
    /// and `.localdomain` come off, lowercased; a generic user is `gruntas`.
    #[test]
    fn r_onb2_7_a_joining_machine_proposes_a_clean_name() {
        assert_eq!(
            proposed(
                "DESKTOP-RC87616.localdomain",
                "elvinas",
                Some("MacBookPro18,1")
            ),
            "elvinas-mbp"
        );
        assert_eq!(
            proposed("studio.local", "elvinas", Some("Mac14,13")),
            "studio"
        );
        assert_eq!(proposed("ubuntu", "root", None), "gruntas-linux");
        assert_eq!(
            proposed("MacBook-Air-3.local", "ada", Some("MacBookAir10,1")),
            "ada-mba"
        );
        assert_eq!(proposed("iMac.local", "ada", Some("iMac21,1")), "ada-imac");
        assert_eq!(
            proposed("Mac-mini.local", "ada", Some("Macmini9,1")),
            "ada-mini"
        );
        assert_eq!(
            proposed("MacBook-Pro.local", "ada", Some("Mac14,3")),
            "ada-mac",
            "a model id with no form is mac"
        );
        for user in ["root", "ubuntu", "runner", "admin", "user"] {
            assert_eq!(proposed("localhost", user, None), "gruntas-linux", "{user}");
        }
        assert_eq!(proposed("raspberrypi", "pi", None), "pi-linux");
        assert_eq!(
            proposed("Build-Box", "ada", None),
            "build-box",
            "not generic: only lowercased"
        );
    }

    /// The lean build's copy of D4's generic list is core's, which hides a
    /// generic Tailscale default (`machine_names::generic_host`).
    #[cfg(feature = "harness")]
    #[test]
    fn the_generic_host_lists_are_cores() {
        use gruntas_client::machine_names as names;
        assert_eq!(
            (GENERIC_PREFIXES, GENERIC_NAMES),
            (names::GENERIC_HOST_PREFIXES, names::GENERIC_HOST_NAMES)
        );
        for host in [
            "DESKTOP-RC87616.localdomain",
            "studio.local",
            "localhost",
            "Build-Box",
        ] {
            assert_eq!(generic(&bare(host)), names::generic_host(host), "{host}");
        }
    }

    /// A name the registry hands back is printed here; an escape sequence in
    /// one never reaches the terminal.
    #[test]
    fn names_are_printed_without_control_characters() {
        assert_eq!(printable("laptop\x1b[31m\u{7}\n"), "laptop[31m");
        assert_eq!(printable("  work laptop "), "work laptop");
    }
}
