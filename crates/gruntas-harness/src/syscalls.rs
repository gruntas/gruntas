//! What a harness whose commands are confined, and everything it starts,
//! may not ask of the kernel (`confine`): what no mount hides and no
//! namespace of its sandbox takes away.
//!
//! - **The kernel's key store**, where a program can keep a login (Codex's
//!   and others' key stores). It belongs to the user, not to a mount:
//!   a command in a sandbox of its own user namespace reads it as the
//!   person does, and one given an empty session key store links the
//!   person's back by its id. So the calls themselves are refused.
//! - **System V IPC and POSIX message queues** (`Ipc::Shared`), where the
//!   harness's sandbox leaves its commands in this machine's (Claude Code's,
//!   seen with 2.1.347): another program's shared memory would be theirs to
//!   attach, and its queues theirs to read. A sandbox with an IPC namespace
//!   of its own keeps them.
//! - **Another architecture's calls**, whole: their numbers are not these,
//!   so a 32-bit program would be a way round. None runs here.
//!
//! Each is answered as a kernel without the call would (`ENOSYS`). A
//! seccomp filter, set as the harness starts, before it is the harness: no
//! process it starts can take it off. It sets `no_new_privs` with it, so a
//! setuid `bwrap` holds nothing there, and the sandbox that needs one
//! refuses to run. Where the filter cannot be set, the harness does not
//! start. Linux alone; elsewhere there is no such store, and nothing is
//! confined.

/// Whether the commands' sandbox leaves them in this machine's System V
/// IPC and message queues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipc {
    Own,
    Shared,
}

/// `cmd` set to start with those calls refused.
#[cfg(target_os = "linux")]
pub fn refuse(cmd: &mut std::process::Command, ipc: Ipc) {
    let filter = filter(ipc);
    // SAFETY: the closure makes two prctl(2) calls, which are
    // async-signal-safe and touch only the child's own state, and reads the
    // filter made before the fork; errno is read right after each.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(cmd, move || {
            let Some(filter) = &filter else { return Err(std::io::Error::from_raw_os_error(libc::ENOSYS)) };
            let prog = libc::sock_fprog { len: filter.len() as libc::c_ushort, filter: filter.as_ptr().cast_mut() };
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn refuse(_: &mut std::process::Command, _: Ipc) {}

/// This architecture as a filter is told it (`AUDIT_ARCH_*`); none on one
/// whose numbers are not known here.
#[cfg(target_os = "linux")]
const ARCH: Option<u32> = if cfg!(target_arch = "x86_64") {
    Some(0xc000_003e)
} else if cfg!(target_arch = "aarch64") {
    Some(0xc000_00b7)
} else {
    None
};

/// The filter's program: none on an architecture `ARCH` does not name.
#[cfg(target_os = "linux")]
fn filter(ipc: Ipc) -> Option<Vec<libc::sock_filter>> {
    const KEYS: [libc::c_long; 3] = [libc::SYS_add_key, libc::SYS_request_key, libc::SYS_keyctl];
    const SHARED: [libc::c_long; 18] = [
        libc::SYS_shmget,
        libc::SYS_shmat,
        libc::SYS_shmctl,
        libc::SYS_shmdt,
        libc::SYS_msgget,
        libc::SYS_msgsnd,
        libc::SYS_msgrcv,
        libc::SYS_msgctl,
        libc::SYS_semget,
        libc::SYS_semop,
        libc::SYS_semctl,
        libc::SYS_semtimedop,
        libc::SYS_mq_open,
        libc::SYS_mq_unlink,
        libc::SYS_mq_timedsend,
        libc::SYS_mq_timedreceive,
        libc::SYS_mq_notify,
        libc::SYS_mq_getsetattr,
    ];
    let op = |code: u32, k: u32| libc::sock_filter { code: code as u16, jt: 0, jf: 0, k };
    // Skips the next instruction, the refusal, unless the test holds.
    let unless = |test: u32, k: u32| libc::sock_filter { code: (libc::BPF_JMP | test | libc::BPF_K) as u16, jt: 0, jf: 1, k };
    let refused = op(libc::BPF_RET | libc::BPF_K, libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32);
    let load = |at: u32| op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, at);
    // `struct seccomp_data`: the call's number, then its architecture.
    let mut out = vec![load(4), libc::sock_filter { code: (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16, jt: 1, jf: 0, k: ARCH? }, refused, load(0)];
    if cfg!(target_arch = "x86_64") {
        // x32's calls say they are x86-64's, with this bit in the number.
        out.extend([unless(libc::BPF_JGE, 0x4000_0000), refused]);
    }
    for call in KEYS.iter().chain(SHARED.iter().filter(|_| ipc == Ipc::Shared)) {
        out.extend([unless(libc::BPF_JEQ, *call as u32), refused]);
    }
    out.push(op(libc::BPF_RET | libc::BPF_K, libc::SECCOMP_RET_ALLOW));
    Some(out)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A process started so, and one it starts, is refused the key store, and
    /// the machine's shared memory and message queues where its sandbox
    /// shares them; the rest of what it asks goes through.
    #[test]
    fn oc01_a_confined_harness_cannot_ask_for_the_kernels_keys_or_shared_memory() {
        // This test's own binary, as the process confined (`asks`).
        let asked = |ipc: Option<Ipc>| {
            let mut c = std::process::Command::new("/bin/sh");
            c.args(["-c", "\"$0\" --exact syscalls::tests::asks --ignored --nocapture"]).arg(crate::daemon::own_exe().unwrap());
            if let Some(ipc) = ipc {
                refuse(&mut c, ipc);
            }
            let out = c.output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            said.lines().find_map(|l| l.split_once("asked: ").map(|(_, a)| a.to_string())).unwrap_or(said)
        };
        assert_eq!(asked(None), "keys yes, memory yes, queues yes");
        assert_eq!(asked(Some(Ipc::Own)), "keys no, memory yes, queues yes");
        assert_eq!(asked(Some(Ipc::Shared)), "keys no, memory no, queues no");
    }

    #[test]
    #[ignore = "run by the test above, as the process it confines"]
    fn asks() {
        let answered = |r: libc::c_long| if r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSYS) { "no" } else { "yes" };
        // SAFETY: KEYCTL operation 0 (an id asked for) on the session's (-3), a
        // private segment of one page, removed at once, and a queue that is
        // not there (each `mq_*` call, on no descriptor and null pointers,
        // which the kernel refuses): none touches this process's memory.
        let (key, shm, queues) = unsafe {
            let key = answered(libc::syscall(libc::SYS_keyctl, 0, -3, 0));
            let id = libc::shmget(libc::IPC_PRIVATE, 4096, 0o600);
            let shm = answered(id.into());
            if id >= 0 {
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            }
            let none = c"gruntas-no-such-queue".as_ptr();
            let null = std::ptr::null::<libc::c_void>();
            let said = [
                answered(libc::syscall(libc::SYS_mq_open, none, libc::O_RDONLY, 0, null)),
                answered(libc::syscall(libc::SYS_mq_unlink, none)),
                answered(libc::syscall(libc::SYS_mq_timedsend, -1, null, 0, 0, null)),
                answered(libc::syscall(libc::SYS_mq_timedreceive, -1, null, 0, null, null)),
                answered(libc::syscall(libc::SYS_mq_notify, -1, null)),
                answered(libc::syscall(libc::SYS_mq_getsetattr, -1, null, null)),
            ];
            let queues = if said.iter().all(|a| *a == said[0]) { said[0] } else { "some" };
            (key, shm, queues)
        };
        println!("\nasked: keys {key}, memory {shm}, queues {queues}");
    }
}
