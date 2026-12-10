//! Whether this machine draws from a battery now (R-SRV-8): a machine on
//! battery takes no one else's work.
//!
//! Each OS has a reader that is a pure function over what that OS says, so
//! it is tested on any machine: the entries of Linux's power-supply class
//! and macOS's `pmset` output. `power` only fetches the input of the one
//! this build runs on.

const POWER_SUPPLY: &str = "/sys/class/power_supply";

fn pmset() -> Option<String> {
    let out = std::process::Command::new("pmset")
        .args(["-g", "batt"])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What this machine draws from now (R-SRV-8): a machine on battery takes no
/// one else's work. `Unknown` is read as mains: a wrong read only changes
/// whether it takes others' work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Power {
    Ac,
    Battery,
    Unknown,
}

/// macOS: the first line of `pmset -g batt`, "Now drawing from 'Battery
/// Power'" or "'AC Power'".
pub(super) fn macos_power(pmset: &str) -> Power {
    if pmset.contains("drawing from 'Battery Power'") {
        Power::Battery
    } else if pmset.contains("drawing from 'AC Power'") {
        Power::Ac
    } else {
        Power::Unknown
    }
}

/// One entry of Linux's power-supply class, the files the rule reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Supply {
    /// `type`: `Mains`, `Battery`, `USB`.
    pub kind: String,
    /// `scope`: `Device` for a mouse's or a headset's battery, which says
    /// nothing of the machine's own power.
    pub scope: Option<String>,
    /// `online`, of a mains supply: `1` plugged in, `0` not.
    pub online: Option<String>,
    /// `status`, of a battery: `Charging`, `Discharging`, `Full`,
    /// `Not charging`, `Unknown`.
    pub status: Option<String>,
}

/// Linux: on battery when the machine's own battery discharges, or when it
/// has mains supplies and none is online; on mains when one is online or
/// its battery charges or is full; otherwise unknown (a desktop with no
/// supply listed, or only devices' batteries).
pub(super) fn linux_power(supplies: &[Supply]) -> Power {
    let own = |s: &&Supply| s.scope.as_deref() != Some("Device");
    let batteries: Vec<&str> = supplies
        .iter()
        .filter(own)
        .filter(|s| s.kind == "Battery")
        .filter_map(|s| s.status.as_deref())
        .collect();
    let mains: Vec<bool> = supplies
        .iter()
        .filter(own)
        .filter(|s| s.kind == "Mains")
        .filter_map(|s| s.online.as_deref())
        .map(|o| o == "1")
        .collect();
    if batteries.contains(&"Discharging") || (!mains.is_empty() && !mains.contains(&true)) {
        Power::Battery
    } else if mains.contains(&true)
        || batteries
            .iter()
            .any(|s| matches!(*s, "Charging" | "Full" | "Not charging"))
    {
        Power::Ac
    } else {
        Power::Unknown
    }
}

/// What this machine draws from, read now. A reader that cannot read says
/// `Unknown`.
pub(crate) fn power() -> Power {
    if cfg!(target_os = "macos") {
        return pmset().map_or(Power::Unknown, |out| macos_power(&out));
    }
    let read = |dir: &std::path::Path, file: &str| {
        std::fs::read_to_string(dir.join(file))
            .ok()
            .map(|s| s.trim().to_string())
    };
    let supplies: Vec<Supply> = std::fs::read_dir(POWER_SUPPLY)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let dir = e.path();
            Supply {
                kind: read(&dir, "type").unwrap_or_default(),
                scope: read(&dir, "scope"),
                online: read(&dir, "online"),
                status: read(&dir, "status"),
            }
        })
        .collect();
    linux_power(&supplies)
}

/// What this machine draws from, as `power` reads it, unless a test pins
/// it: `GRUNTAS_TEST_POWER=battery` or `ac`, in a debug build, as the
/// daemon's announcement takes it.
pub(super) fn power_unless_pinned(pin: &str) -> Power {
    match pin {
        "battery" if cfg!(debug_assertions) => Power::Battery,
        "ac" if cfg!(debug_assertions) => Power::Ac,
        _ => power(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-SRV-8: `pmset -g batt` as a laptop on battery, a laptop on mains and
    /// a desktop say it.
    #[test]
    fn r_srv_8_macos_reads_what_pmset_draws_from() {
        let battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t87%; discharging; 5:12 remaining present: true\n";
        let ac = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        let desktop = "Now drawing from 'AC Power'\n";
        assert_eq!(macos_power(battery), Power::Battery);
        assert_eq!(macos_power(ac), Power::Ac);
        assert_eq!(macos_power(desktop), Power::Ac);
        assert_eq!(macos_power(""), Power::Unknown);
    }

    fn mains(online: &str) -> Supply {
        Supply {
            kind: "Mains".into(),
            online: Some(online.into()),
            ..Supply::default()
        }
    }

    fn battery(status: &str) -> Supply {
        Supply {
            kind: "Battery".into(),
            status: Some(status.into()),
            ..Supply::default()
        }
    }

    /// R-SRV-8: the power-supply class as a laptop on and off mains, a
    /// desktop with none, and one with only a wireless mouse's batteries.
    #[test]
    fn r_srv_8_linux_reads_the_mains_and_the_machines_own_battery() {
        assert_eq!(linux_power(&[mains("1"), battery("Charging")]), Power::Ac);
        assert_eq!(linux_power(&[mains("1"), battery("Full")]), Power::Ac);
        assert_eq!(
            linux_power(&[mains("0"), battery("Discharging")]),
            Power::Battery
        );
        assert_eq!(linux_power(&[mains("0")]), Power::Battery, "AC offline");
        assert_eq!(linux_power(&[mains("1")]), Power::Ac, "AC online");
        assert_eq!(
            linux_power(&[battery("Discharging")]),
            Power::Battery,
            "BAT discharging, no AC entry"
        );
        assert_eq!(
            linux_power(&[battery("Charging")]),
            Power::Ac,
            "BAT charging"
        );
        assert_eq!(linux_power(&[battery("Unknown")]), Power::Unknown);
        assert_eq!(linux_power(&[]), Power::Unknown, "none");
        // Captured from a desktop with a wireless mouse and keyboard.
        let device = |s: &str| Supply {
            kind: "Battery".into(),
            scope: Some("Device".into()),
            online: Some("1".into()),
            status: Some(s.into()),
        };
        assert_eq!(
            linux_power(&[device("Discharging"), device("Discharging")]),
            Power::Unknown
        );
        assert_eq!(
            linux_power(&[mains("1"), battery("Full"), device("Discharging")]),
            Power::Ac
        );
        // A USB-C port's supply is not the mains.
        assert_eq!(
            linux_power(&[
                Supply {
                    kind: "USB".into(),
                    online: Some("0".into()),
                    ..Supply::default()
                },
                mains("1")
            ]),
            Power::Ac
        );
    }
}
