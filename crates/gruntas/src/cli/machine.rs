//! What this machine is called: on the workspace's device list, and on the
//! browser login that names it and the key that login mints. One rule for
//! both, in the lean build too, where `gruntas login` lives.

use super::Ctx;

/// `--name`, else GRUNTAS_DEVICE_NAME, else its host name, which is what a
/// person recognises it by — and which the registry sees in the clear, so
/// either of the first two keeps it from going there. Control characters
/// are dropped: the name is printed on other machines' terminals.
/// `--name` is the sync commands' flag, so the lean build has none.
pub(super) fn name(ctx: &Ctx) -> String {
    #[cfg(feature = "harness")]
    let given = ctx.f.name.clone();
    #[cfg(not(feature = "harness"))]
    let given = String::new();
    let chosen = if given.is_empty() { ctx.env("GRUNTAS_DEVICE_NAME") } else { given };
    let name = if chosen.trim().is_empty() { proposed(&host_name(), "", None) } else { chosen };
    printable(&name)
}

/// The name a joining machine proposes from its host name, its OS user and
/// its Mac's model id (Onboarding A's D4, which A06 lands): until then, the
/// host name as it is.
pub(super) fn proposed(host: &str, _user: &str, _mac_model: Option<&str>) -> String {
    host.to_string()
}

/// `s` without control characters: what a registry sends back is printed
/// here, and an escape sequence in a name must not reach the terminal.
pub(super) fn printable(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string()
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
    #[ignore = "A06 R-ONB2-7: a joining machine proposes a clean name (D4)"]
    fn r_onb2_7_a_joining_machine_proposes_a_clean_name() {
        assert_eq!(proposed("DESKTOP-RC87616.localdomain", "elvinas", Some("MacBookPro18,1")), "elvinas-mbp");
        assert_eq!(proposed("studio.local", "elvinas", Some("Mac14,13")), "studio");
        assert_eq!(proposed("ubuntu", "root", None), "gruntas-linux");
        assert_eq!(proposed("MacBook-Air-3.local", "ada", Some("MacBookAir10,1")), "ada-mba");
        assert_eq!(proposed("iMac.local", "ada", Some("iMac21,1")), "ada-imac");
        assert_eq!(proposed("Mac-mini.local", "ada", Some("Macmini9,1")), "ada-mini");
        assert_eq!(proposed("MacBook-Pro.local", "ada", Some("Mac14,3")), "ada-mac", "a model id with no form is mac");
        for user in ["root", "ubuntu", "runner", "admin", "user"] {
            assert_eq!(proposed("localhost", user, None), "gruntas-linux", "{user}");
        }
        assert_eq!(proposed("raspberrypi", "pi", None), "pi-linux");
        assert_eq!(proposed("Build-Box", "ada", None), "build-box", "not generic: only lowercased");
    }

    /// A name the registry hands back is printed here; an escape sequence in
    /// one never reaches the terminal.
    #[test]
    fn names_are_printed_without_control_characters() {
        assert_eq!(printable("laptop\x1b[31m\u{7}\n"), "laptop[31m");
        assert_eq!(printable("  work laptop "), "work laptop");
    }
}
