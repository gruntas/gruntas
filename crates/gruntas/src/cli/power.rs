//! Whether this machine has a battery: a laptop, by the rule the always-on
//! step uses for its default (R-EASE-3) — yes on a machine with none, no on
//! one with. A wrong guess only changes the default of a question. And
//! whether it draws from one now (`power`, R-SRV-8): a machine on battery
//! takes no one else's work.
//!
//! Each OS has a reader that is a pure function over what that OS says, so
//! it is tested on any machine: the entries of Linux's power-supply class,
//! macOS's `pmset` output, and Windows' system power status. `has_battery`
//! and `power` only fetch the input of the one this build runs on.

/// Linux: the names in `/sys/class/power_supply`. A laptop's battery is a
/// `BAT*` entry; a mouse's or a phone's shows as another name (`hidpp_…`,
/// `ucsi-…`) and a mains adapter as `AC`/`ADP*`.
pub(super) fn linux_has_battery(entries: &[String]) -> bool {
    entries.iter().any(|name| name.starts_with("BAT"))
}

/// macOS: the output of `pmset -g batt`. A laptop lists an `InternalBattery`
/// and draws from `Battery Power` or `AC Power`; a desktop says only
/// `AC Power`.
pub(super) fn macos_has_battery(pmset: &str) -> bool {
    pmset.contains("InternalBattery") || pmset.contains("Battery Power")
}

/// Windows: the fields of `SYSTEM_POWER_STATUS` the rule reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct WindowsPowerStatus {
    /// `BatteryFlag`: a bit set (high 1, low 2, critical 4, charging 8), 128
    /// for no system battery, 255 for unknown.
    pub battery_flag: u8,
}

/// Windows: a battery unless the status says there is none (128). Unknown
/// (255) is read as none: asked on a desktop that cannot say, "no battery"
/// is the likelier.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn windows_has_battery(status: &WindowsPowerStatus) -> bool {
    !matches!(status.battery_flag, 128 | 255)
}

/// What this machine says, read now. A reader that cannot read — no sysfs,
/// no `pmset` — says there is none.
pub(super) fn has_battery() -> bool {
    if cfg!(target_os = "macos") {
        return pmset().is_some_and(|out| macos_has_battery(&out));
    }
    let names: Vec<String> = std::fs::read_dir(POWER_SUPPLY).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    linux_has_battery(&names)
}

const POWER_SUPPLY: &str = "/sys/class/power_supply";

fn pmset() -> Option<String> {
    let out = std::process::Command::new("pmset").args(["-g", "batt"]).stdin(std::process::Stdio::null()).output().ok()?;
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
    let batteries: Vec<&str> = supplies.iter().filter(own).filter(|s| s.kind == "Battery").filter_map(|s| s.status.as_deref()).collect();
    let mains: Vec<bool> = supplies.iter().filter(own).filter(|s| s.kind == "Mains").filter_map(|s| s.online.as_deref()).map(|o| o == "1").collect();
    if batteries.contains(&"Discharging") || (!mains.is_empty() && !mains.contains(&true)) {
        Power::Battery
    } else if mains.contains(&true) || batteries.iter().any(|s| matches!(*s, "Charging" | "Full" | "Not charging")) {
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
    let read = |dir: &std::path::Path, file: &str| std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string());
    let supplies: Vec<Supply> = std::fs::read_dir(POWER_SUPPLY)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let dir = e.path();
            Supply { kind: read(&dir, "type").unwrap_or_default(), scope: read(&dir, "scope"), online: read(&dir, "online"), status: read(&dir, "status") }
        })
        .collect();
    linux_power(&supplies)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn linux_a_bat_entry_is_a_laptop_and_other_supplies_are_not() {
        assert!(linux_has_battery(&names(&["AC", "BAT0"])));
        assert!(linux_has_battery(&names(&["BAT1"])));
        assert!(!linux_has_battery(&names(&["AC", "ADP1"])));
        assert!(!linux_has_battery(&names(&["hidpp_battery_0", "ucsi-source-psy-USBC000:001"])));
        assert!(!linux_has_battery(&[]));
    }

    #[test]
    fn macos_an_internal_battery_is_a_laptop_and_ac_alone_is_not() {
        let laptop = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t87%; discharging; 5:12 remaining present: true\n";
        let plugged = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=4653155)\t100%; charged; 0:00 remaining present: true\n";
        let desktop = "Now drawing from 'AC Power'\n";
        assert!(macos_has_battery(laptop));
        assert!(macos_has_battery(plugged));
        assert!(!macos_has_battery(desktop));
        assert!(!macos_has_battery(""));
    }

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
        Supply { kind: "Mains".into(), online: Some(online.into()), ..Supply::default() }
    }

    fn battery(status: &str) -> Supply {
        Supply { kind: "Battery".into(), status: Some(status.into()), ..Supply::default() }
    }

    /// R-SRV-8: the power-supply class as a laptop on and off mains, a
    /// desktop with none, and one with only a wireless mouse's batteries.
    #[test]
    fn r_srv_8_linux_reads_the_mains_and_the_machines_own_battery() {
        assert_eq!(linux_power(&[mains("1"), battery("Charging")]), Power::Ac);
        assert_eq!(linux_power(&[mains("1"), battery("Full")]), Power::Ac);
        assert_eq!(linux_power(&[mains("0"), battery("Discharging")]), Power::Battery);
        assert_eq!(linux_power(&[mains("0")]), Power::Battery, "AC offline");
        assert_eq!(linux_power(&[mains("1")]), Power::Ac, "AC online");
        assert_eq!(linux_power(&[battery("Discharging")]), Power::Battery, "BAT discharging, no AC entry");
        assert_eq!(linux_power(&[battery("Charging")]), Power::Ac, "BAT charging");
        assert_eq!(linux_power(&[battery("Unknown")]), Power::Unknown);
        assert_eq!(linux_power(&[]), Power::Unknown, "none");
        // Captured from a desktop with a wireless mouse and keyboard.
        let device = |s: &str| Supply { kind: "Battery".into(), scope: Some("Device".into()), online: Some("1".into()), status: Some(s.into()) };
        assert_eq!(linux_power(&[device("Discharging"), device("Discharging")]), Power::Unknown);
        assert_eq!(linux_power(&[mains("1"), battery("Full"), device("Discharging")]), Power::Ac);
        // A USB-C port's supply is not the mains.
        assert_eq!(linux_power(&[Supply { kind: "USB".into(), online: Some("0".into()), ..Supply::default() }, mains("1")]), Power::Ac);
    }

    #[test]
    fn windows_no_system_battery_is_a_desktop() {
        assert!(windows_has_battery(&WindowsPowerStatus { battery_flag: 1 }));
        assert!(windows_has_battery(&WindowsPowerStatus { battery_flag: 8 }));
        assert!(windows_has_battery(&WindowsPowerStatus { battery_flag: 9 }));
        assert!(!windows_has_battery(&WindowsPowerStatus { battery_flag: 128 }));
        assert!(!windows_has_battery(&WindowsPowerStatus { battery_flag: 255 }));
    }
}
