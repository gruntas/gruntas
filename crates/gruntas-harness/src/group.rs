//! The process groups of every backend process this gruntas has running, kept
//! process-wide: a backend runs in its own group (so a Ctrl-C at the
//! terminal is gruntas's to turn into an interrupt), which also means nothing
//! stops it when gruntas leaves without letting go of it. Stopping a backend
//! normally releases its group here; leaving at once — a second Ctrl-C,
//! `std::process::exit` — calls `kill_all` first, so no vendor process, and
//! nothing it started, outlives gruntas.

use std::sync::Mutex;

static GROUPS: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn groups() -> std::sync::MutexGuard<'static, Vec<i32>> {
    GROUPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A backend process started in a group of its own (its pid is the group's
/// id).
pub fn register(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 0) {
        groups().push(pid);
    }
}

/// The group was stopped; it is not gruntas's to kill any more.
pub fn release(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        groups().retain(|g| *g != pid);
    }
}

/// How a backend whose pipes closed ended, as `look` says it: looked for a
/// moment, since the pipes go first.
pub fn ended(mut look: impl FnMut() -> Option<std::process::ExitStatus>) -> Option<std::process::ExitStatus> {
    for _ in 0..20 {
        if let Some(status) = look() {
            return Some(status);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    None
}

/// The groups still running.
pub fn running() -> Vec<i32> {
    groups().clone()
}

/// SIGKILLs every group still registered: for a gruntas about to exit
/// without the time to stop its backends politely.
pub fn kill_all() {
    for pid in std::mem::take(&mut *groups()) {
        #[cfg(unix)]
        // SAFETY: a signal to a process group this process created.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        #[cfg(not(unix))]
        let _ = pid;
    }
}

/// The most memory process `pid` has held, in bytes: its peak resident
/// set, as Linux keeps it (`VmHWM`). None elsewhere, and for a process
/// gone or never started (`pid` 0).
pub fn peak_rss(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        vm_hwm(&status)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// `VmHWM:   123456 kB` in a `/proc/<pid>/status`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vm_hwm(status: &str) -> Option<u64> {
    let kb = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FL05: the peak resident set, from `/proc/<pid>/status`.
    #[test]
    fn fl05_peak_rss_reads_vm_hwm() {
        assert_eq!(vm_hwm("Name:\tclaude\nVmPeak:\t  900 kB\nVmHWM:\t   3072 kB\nVmRSS:\t 1024 kB\n"), Some(3 * 1024 * 1024));
        assert_eq!(vm_hwm("Name:\tzombie\n"), None);
        assert_eq!(peak_rss(0), None);
        #[cfg(target_os = "linux")]
        assert!(peak_rss(std::process::id()).is_some_and(|b| b > 0), "this process has a peak");
    }
}
