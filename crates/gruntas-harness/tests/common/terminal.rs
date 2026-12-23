//! A program at a terminal of its own, for the tests of what `gruntas
//! providers share` does at one: a pseudo-terminal the test types at,
//! reads, and asks the settings of. Not the program's controlling
//! terminal: a test sends a signal itself, with `signal`.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Terminal {
    master: OwnedFd,
    /// Held, so the terminal outlives the program and its settings can
    /// still be read.
    _slave: OwnedFd,
    child: Child,
    shown: Arc<Mutex<Vec<u8>>>,
}

#[allow(dead_code)]
impl Terminal {
    /// `cmd` with the terminal as its stdin, stdout and stderr.
    pub fn run(mut cmd: Command) -> Terminal {
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty fills two descriptors, which nothing else owns.
        let (master, slave) = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut()
                ),
                0
            );
            for fd in [master, slave] {
                assert_eq!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC), 0);
            }
            (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
        };
        let end = || Stdio::from(slave.try_clone().unwrap());
        let child = cmd
            .stdin(end())
            .stdout(end())
            .stderr(end())
            .spawn()
            .unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let (from, to) = (master.try_clone().unwrap(), shown.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                // SAFETY: `buf` is writable for its length.
                let n = unsafe { libc::read(from.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    return;
                }
                to.lock().unwrap().extend_from_slice(&buf[..n as usize]);
            }
        });
        Terminal {
            master,
            _slave: slave,
            child,
            shown,
        }
    }

    /// This test binary again, at the one test `name`, with `env` set.
    pub fn this_test(name: &str, env: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([name, "--exact", "--nocapture"])
            .envs(env.iter().copied());
        cmd
    }

    pub fn shown(&self) -> String {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).into_owned()
    }

    /// Waits until `text` is on the terminal.
    pub fn wait_for(&self, text: &str) {
        let started = Instant::now();
        while !self.shown().contains(text) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "{text:?} never came: {:?}",
                self.shown()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn type_keys(&self, keys: &[u8]) {
        // SAFETY: `keys` is readable for its length.
        let n = unsafe { libc::write(self.master.as_raw_fd(), keys.as_ptr().cast(), keys.len()) };
        assert_eq!(n, keys.len() as isize);
    }

    pub fn signal(&self, sig: i32) {
        // SAFETY: the child is this test's own, and not waited for yet.
        assert_eq!(unsafe { libc::kill(self.child.id() as i32, sig) }, 0);
    }

    /// Whether the terminal echoes, and whether it reads by lines.
    pub fn echo_and_lines(&self) -> (bool, bool) {
        // SAFETY: a termios is plain data, filled by tcgetattr.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: the slave end is open for as long as `self`.
        assert_eq!(
            unsafe { libc::tcgetattr(self._slave.as_raw_fd(), &mut t) },
            0
        );
        (t.c_lflag & libc::ECHO != 0, t.c_lflag & libc::ICANON != 0)
    }

    /// The program's exit, killed when it takes more than 20 seconds.
    pub fn ended(&mut self) -> ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                // What it wrote last is read by the thread.
                std::thread::sleep(Duration::from_millis(100));
                return status;
            }
            if started.elapsed() > Duration::from_secs(20) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("it never ended: {:?}", self.shown());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
