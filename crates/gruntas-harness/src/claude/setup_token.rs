//! `claude setup-token`, Claude Code's own sign-in for a machine with no
//! browser of its own, run for `gruntas providers share` (the login copy
//! spec, D3, R-LOGIN-2, R-LOGIN-11). gruntas runs no OAuth itself: Claude
//! Code opens the browser, the person approves, and Claude Code prints a
//! long-lived token, which gruntas keeps and never shows.
//!
//! Claude Code prints that token on the screen itself. So on Unix it runs
//! in a pseudo-terminal of gruntas's own: the person's keystrokes are
//! relayed in (`c` copies the sign-in URL; a code can be pasted), with the
//! person's terminal in raw mode, restored on every way out, and the
//! screen relayed out up to where the token's heading starts. From there
//! nothing more is shown, and once Claude Code is done a fixed reset puts
//! back every terminal mode its screen may have turned on, whose own "off"
//! came after the heading. The token is taken from what followed as the
//! spike (LC01) found it printed: the escapes stripped, the lines after the
//! heading, and of them only the lines made entirely of token characters,
//! joined, up to the first line that is not one. Joining more runs into
//! the words after it, and the token taken is refused. A token shorter than
//! any Claude Code prints is refused too.
//!
//! The relay knows the token only by its heading's words. A Claude Code
//! that exits as done with no such heading on its screen showed everything
//! it printed, the token too if it printed one: that run is
//! `Stopped::MayBeShown`, never a success (docs/security/threat-model.md).
//!
//! The person can always get out: a second Ctrl-C, or a first that Claude
//! Code has not ended within `GIVE_UP`, hangs up its whole session and then
//! kills it. SIGINT, SIGTERM and SIGHUP sent to gruntas are held for the
//! run: SIGINT is passed in as a Ctrl-C, and SIGTERM or SIGHUP end Claude
//! Code, restore the terminal and then end gruntas as they would have. A
//! change of the terminal's size is passed in.
//!
//! With no pseudo-terminal (off Unix, or one that cannot be opened),
//! Claude Code runs on the person's own terminal, where the token is shown,
//! and the token is pasted at a prompt that does not echo it.

use crate::instances::Backend;
use gruntas_client::logins::Login;
use gruntas_client::Zeroizing;
use std::path::Path;

/// The heading Claude Code prints the token under, as compared: with no
/// whitespace, which the pseudo-terminal's output drops anyway (Claude
/// Code positions its text with cursor moves).
const HEADING: &[u8] = b"YourOAuthtoken";

/// The fewest characters a token Claude Code prints has: what is shorter
/// was not taken whole.
const SHORTEST: usize = 80;

/// Why a run gave no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The person stopped it (Ctrl-C).
    Cancelled,
    /// Claude Code is not where the account says it is.
    NotInstalled,
    /// Claude Code exited as done with no token heading on its screen: all
    /// of it was shown, a token it printed included.
    MayBeShown,
    /// It failed, or printed no token gruntas could take.
    Failed,
}

/// Runs `claude setup-token` for the account `b`, in `dir` (gruntas's own
/// directory, never a repository whose settings nobody trusted), and
/// gives the token it printed. It runs on Claude Code's own sign-in, never
/// on a token the account received (`shared_login`).
pub fn run(b: &Backend, dir: &Path) -> Result<Login, Stopped> {
    let own = Backend { shared_login: None, ..b.clone() };
    let mut cmd = super::auth::command(&own, &["setup-token"]);
    cmd.current_dir(dir);
    imp::run(cmd)
}

/// Whether `c` can be in a token.
fn token_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
}

/// Whether `token` looks like one Claude Code prints, whole.
fn sane(token: &[u8]) -> bool {
    token.len() >= SHORTEST && token.iter().copied().all(token_byte)
}

/// Where the escape that starts at `screen[i]` (just after its `ESC`)
/// ends: control sequences (`[ … final`), operating system commands and
/// strings (`] … BEL` or `ESC \`), the ones with intermediates (`( B`, a
/// charset), and the two-byte ones.
fn escape_end(screen: &[u8], mut i: usize) -> usize {
    match screen.get(i).copied() {
        Some(b'[') => {
            i += 1;
            while i < screen.len() && !(0x40..=0x7e).contains(&screen[i]) {
                i += 1;
            }
            i + 1
        }
        Some(b']' | b'P' | b'_' | b'^' | b'X') => {
            i += 1;
            while i < screen.len() {
                if screen[i] == 0x07 {
                    return i + 1;
                }
                if screen[i] == 0x1b && screen.get(i + 1) == Some(&b'\\') {
                    return i + 2;
                }
                i += 1;
            }
            i
        }
        Some(_) => {
            while i < screen.len() && (0x20..=0x2f).contains(&screen[i]) {
                i += 1;
            }
            i + 1
        }
        None => i,
    }
}

/// Each byte of the screen's text, with where it is on the screen, every
/// terminal escape left out (`escape_end`).
fn scan(screen: &[u8], mut keep: impl FnMut(usize, u8)) {
    let mut i = 0;
    while i < screen.len() {
        if screen[i] == 0x1b {
            i = escape_end(screen, i + 1);
            continue;
        }
        keep(i, screen[i]);
        i += 1;
    }
}

/// The screen's text, escapes taken out.
fn strip(screen: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(screen.len()));
    scan(screen, |_, c| out.push(c));
    out
}

/// Where on `screen` the token's heading starts: the offset of its first
/// byte, escapes and whitespace passed over. None before it is all there.
fn heading_at(screen: &[u8]) -> Option<usize> {
    let mut squeezed = Zeroizing::new(Vec::with_capacity(screen.len()));
    let mut at = Vec::with_capacity(screen.len());
    scan(screen, |i, c| {
        if !c.is_ascii_whitespace() {
            squeezed.push(c);
            at.push(i);
        }
    });
    squeezed.windows(HEADING.len()).position(|w| w == HEADING).map(|p| at[p])
}

/// Whether the line holds the heading, its whitespace passed over.
fn holds_heading(line: &[u8]) -> bool {
    (0..line.len()).any(|start| {
        let mut want = HEADING.iter().peekable();
        for &c in &line[start..] {
            let Some(&&w) = want.peek() else { break };
            if c.is_ascii_whitespace() {
                continue;
            }
            if c != w {
                return false;
            }
            want.next();
        }
        want.peek().is_none()
    })
}

/// The token on `screen`: after the last heading that has one, the lines
/// made entirely of token characters, joined, from the first to the first
/// line that is not one. Blank lines between the heading and the token are
/// passed over. One that does not look whole is none.
fn capture(screen: &[u8]) -> Option<Login> {
    let text = strip(screen);
    let lines: Vec<&[u8]> = text.split(|c| *c == b'\n').map(<[u8]>::trim_ascii).collect();
    for at in (0..lines.len()).rev().filter(|i| holds_heading(lines[*i])) {
        let mut token = Zeroizing::new(Vec::with_capacity(text.len()));
        for l in lines[at + 1..].iter().skip_while(|l| l.is_empty()) {
            if l.is_empty() || !l.iter().copied().all(token_byte) {
                break;
            }
            token.extend_from_slice(l);
        }
        if !token.is_empty() {
            return sane(&token).then(|| Login::new(std::mem::take(&mut *token)));
        }
    }
    None
}

/// The run on the person's own terminal, the token pasted after: where
/// there is no pseudo-terminal. Claude Code shows the token there.
mod paste {
    use super::{sane, Stopped};
    use gruntas_client::logins::Login;
    use gruntas_client::Zeroizing;
    use std::io::{BufRead, Write};
    use std::process::Command;

    /// What Windows gives a process a Ctrl-C ended.
    #[cfg(windows)]
    const CONTROL_C_EXIT: i32 = 0xC000013A_u32 as i32;

    fn cancelled(status: std::process::ExitStatus) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            status.signal() == Some(libc::SIGINT) || status.code() == Some(130)
        }
        #[cfg(windows)]
        {
            status.code() == Some(CONTROL_C_EXIT)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = status;
            false
        }
    }

    pub(super) fn run(mut cmd: Command) -> Result<Login, Stopped> {
        let status = {
            // A Ctrl-C on the terminal reaches gruntas too: held, so it
            // stops Claude Code alone.
            #[cfg(unix)]
            let _held = super::imp::Held::install();
            cmd.status()
        };
        let status = match status {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Stopped::NotInstalled),
            Err(_) => return Err(Stopped::Failed),
            Ok(s) => s,
        };
        if cancelled(status) {
            return Err(Stopped::Cancelled);
        }
        if !status.success() {
            return Err(Stopped::Failed);
        }
        let mut err = std::io::stderr();
        // What is pasted must not be shown: with no way to hide it, it is
        // not asked for.
        let Some(_quiet) = echo::off() else {
            let _ = writeln!(err, "This terminal can't hide what is pasted into it, so the token isn't asked for here.");
            return Err(Stopped::Failed);
        };
        let _ = writeln!(err, "Paste the token Claude printed above, then press Enter on an empty line. What you paste is not shown.");
        let _ = err.flush();
        let token = read_token();
        let _ = writeln!(err);
        match token {
            Some(t) if sane(t.as_bytes()) => Ok(Login::new(t.as_bytes().to_vec())),
            _ => Err(Stopped::Failed),
        }
    }

    /// The lines pasted, joined, up to an empty one: a token copied from a
    /// wrapped screen comes as more than one.
    fn read_token() -> Option<Zeroizing<String>> {
        let mut token = Zeroizing::new(String::with_capacity(4096));
        let mut line = Zeroizing::new(String::with_capacity(4096));
        let mut stdin = std::io::stdin().lock();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) => return Some(token),
                Ok(_) if line.trim().is_empty() => return Some(token),
                Ok(_) => token.push_str(line.trim()),
                Err(_) => return None,
            }
        }
    }

    #[cfg(unix)]
    mod echo {
        /// The terminal's echo, put back when dropped.
        pub struct Off(libc::termios);

        pub fn off() -> Option<Off> {
            // SAFETY: a termios is plain data, filled by tcgetattr.
            let mut was: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: stdin is a descriptor; tcgetattr fails on one that is no terminal.
            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut was) } != 0 {
                return None;
            }
            let mut quiet = was;
            quiet.c_lflag &= !(libc::ECHO | libc::ECHONL);
            // SAFETY: stdin is a terminal, `quiet` a valid termios.
            (unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet) } == 0).then_some(Off(was))
        }

        impl Drop for Off {
            fn drop(&mut self) {
                // SAFETY: the terminal's own settings, read in `off`.
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0) };
            }
        }
    }

    #[cfg(windows)]
    mod echo {
        const STD_INPUT_HANDLE: u32 = -10i32 as u32;
        const ENABLE_ECHO_INPUT: u32 = 0x4;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> *mut core::ffi::c_void;
            fn GetConsoleMode(console: *mut core::ffi::c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(console: *mut core::ffi::c_void, mode: u32) -> i32;
        }

        /// The console's echo, put back when dropped.
        pub struct Off(*mut core::ffi::c_void, u32);

        pub fn off() -> Option<Off> {
            let mut mode = 0;
            // SAFETY: the process's own stdin handle, and a mode written by the call.
            unsafe {
                let h = GetStdHandle(STD_INPUT_HANDLE);
                (GetConsoleMode(h, &mut mode) != 0 && SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) != 0).then_some(Off(h, mode))
            }
        }

        impl Drop for Off {
            fn drop(&mut self) {
                // SAFETY: the mode the console had, on the handle it was read from.
                unsafe { SetConsoleMode(self.0, self.1) };
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    mod echo {
        pub fn off() -> Option<()> {
            None
        }
    }
}

#[cfg(not(unix))]
mod imp {
    pub(super) use super::paste::run;
}

#[cfg(unix)]
mod imp {
    use super::{capture, heading_at, Stopped};
    use gruntas_client::logins::Login;
    use gruntas_client::Zeroizing;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::{Duration, Instant};

    /// What of the screen before the heading is kept to find it in: the
    /// heading can arrive split across reads.
    const BEFORE_HEADING: usize = 4096;
    /// One read's most.
    const READ: usize = 4096;
    /// The most of the screen kept in all: the token and the lines around
    /// it are far smaller. Held from the start, so it never moves (and
    /// leaves no copy behind where it was).
    const SCREEN: usize = 64 * 1024;
    /// Ctrl-C, as raw mode passes it on.
    const INTERRUPT: u8 = 0x03;
    /// How long a Ctrl-C has to end Claude Code before its session is hung up.
    const GIVE_UP: Duration = Duration::from_secs(3);
    /// How long a hung-up session has before it is killed.
    const KILL_AFTER: Duration = Duration::from_secs(1);
    /// How long Claude Code has to exit once its screen has closed.
    const CLOSING: Duration = Duration::from_secs(2);
    /// What puts the person's terminal back as Claude Code's screen may
    /// have left it, its own "off" never relayed after the heading: colours
    /// and styles, bracketed paste, focus reports, the kitty keyboard and
    /// modifyOtherKeys, mouse reports, and the cursor shown.
    const RESET: &str = "\x1b[0m\x1b[?2004l\x1b[?1004l\x1b[<u\x1b[>4;0m\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25h";

    /// The person's terminal in raw mode, put back as it was when dropped:
    /// on every way out, a panic's included.
    struct Raw {
        fd: RawFd,
        was: libc::termios,
    }

    impl Raw {
        fn enter(fd: RawFd) -> Option<Raw> {
            // SAFETY: a termios is plain data, filled by tcgetattr.
            let mut was: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: `fd` is a descriptor; tcgetattr fails on one that is no terminal.
            if unsafe { libc::isatty(fd) } != 1 || unsafe { libc::tcgetattr(fd, &mut was) } != 0 {
                return None;
            }
            let mut raw = was;
            // SAFETY: `raw` is a valid termios.
            unsafe { libc::cfmakeraw(&mut raw) };
            // SAFETY: `fd` is a terminal, `raw` a valid termios.
            (unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } == 0).then_some(Raw { fd, was })
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // SAFETY: the terminal's own settings, read in `enter`.
            unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.was) };
        }
    }

    /// The write end of the pipe the held signals are told on; -1 with none.
    static TOLD: AtomicI32 = AtomicI32::new(-1);
    /// One run holds the signals at a time.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    /// The signals held for a run.
    const HELD: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGWINCH];

    extern "C" fn told(sig: libc::c_int) {
        let fd = TOLD.load(Ordering::SeqCst);
        if fd >= 0 {
            let b = sig as u8;
            // SAFETY: write is async-signal-safe; one byte from the stack.
            unsafe { libc::write(fd, (&b as *const u8).cast(), 1) };
        }
    }

    /// Sets close-on-exec and, when asked, non-blocking on `fd`.
    fn flags(fd: RawFd, nonblocking: bool) -> bool {
        // SAFETY: fcntl on a descriptor this process owns.
        unsafe {
            if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
                return false;
            }
            if nonblocking {
                let was = libc::fcntl(fd, libc::F_GETFL);
                return was >= 0 && libc::fcntl(fd, libc::F_SETFL, was | libc::O_NONBLOCK) == 0;
            }
        }
        true
    }

    /// SIGINT, SIGTERM, SIGHUP and SIGWINCH held while it lives: each told
    /// on a pipe the relay polls, never acting on gruntas. Put back as
    /// they were when dropped. (A child's handlers are its own defaults
    /// again once it starts Claude Code.)
    pub(super) struct Held {
        read: OwnedFd,
        _write: OwnedFd,
        was: Vec<(libc::c_int, libc::sigaction)>,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Held {
        pub(super) fn install() -> Option<Held> {
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let mut fds = [-1; 2];
            // SAFETY: pipe fills two descriptors.
            if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
                return None;
            }
            // SAFETY: pipe gave both, and nothing else owns them.
            let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
            if !flags(read.as_raw_fd(), true) || !flags(write.as_raw_fd(), true) {
                return None;
            }
            TOLD.store(write.as_raw_fd(), Ordering::SeqCst);
            let mut was = Vec::new();
            for sig in HELD {
                // SAFETY: a sigaction is plain data; the handler only writes to the pipe.
                unsafe {
                    let mut new: libc::sigaction = std::mem::zeroed();
                    new.sa_sigaction = told as extern "C" fn(libc::c_int) as libc::sighandler_t;
                    libc::sigemptyset(&mut new.sa_mask);
                    let mut old: libc::sigaction = std::mem::zeroed();
                    if libc::sigaction(sig, &new, &mut old) == 0 {
                        was.push((sig, old));
                    }
                }
            }
            Some(Held { read, _write: write, was, _one: one })
        }

        fn fd(&self) -> RawFd {
            self.read.as_raw_fd()
        }

        /// The signals told since last asked.
        fn take(&self) -> Vec<libc::c_int> {
            let mut buf = [0u8; 64];
            let mut out = Vec::new();
            loop {
                let got = read(self.fd(), &mut buf);
                if got <= 0 {
                    return out;
                }
                out.extend(buf[..got as usize].iter().map(|b| libc::c_int::from(*b)));
            }
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            for (sig, old) in &self.was {
                // SAFETY: the action the signal had, read in `install`.
                unsafe { libc::sigaction(*sig, old, std::ptr::null_mut()) };
            }
            TOLD.store(-1, Ordering::SeqCst);
        }
    }

    /// The size of the person's terminal, for Claude Code's screen to be
    /// drawn to: 80 by 24 when there is none.
    fn size() -> libc::winsize {
        for fd in [libc::STDERR_FILENO, libc::STDIN_FILENO, libc::STDOUT_FILENO] {
            // SAFETY: a winsize is plain data, filled by the ioctl.
            let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
            // SAFETY: TIOCGWINSZ writes a winsize, and fails on a descriptor that is no terminal.
            if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
                return ws;
            }
        }
        libc::winsize { ws_row: 24, ws_col: 80, ws_xpixel: 0, ws_ypixel: 0 }
    }

    fn read(fd: RawFd, buf: &mut [u8]) -> isize {
        // SAFETY: `buf` is writable for its length.
        unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) }
    }

    fn interrupted() -> bool {
        std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
    }

    fn write_all(fd: RawFd, mut buf: &[u8]) {
        while !buf.is_empty() {
            // SAFETY: `buf` is readable for its length.
            let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
            if n <= 0 {
                if n < 0 && interrupted() {
                    continue;
                }
                return;
            }
            buf = &buf[n as usize..];
        }
    }

    /// `sig` to Claude Code's whole session: it leads its own.
    fn signal(pid: i32, sig: libc::c_int) {
        // SAFETY: kill takes any pid and signal; this one's group is the child's.
        unsafe { libc::kill(-pid, sig) };
    }

    /// Claude Code's exit, once its screen is done: given `CLOSING` to
    /// exit by itself, then hung up, then killed.
    fn finish(child: &mut Child) -> std::io::Result<ExitStatus> {
        let pid = child.id() as i32;
        for (wait, then) in [(CLOSING, libc::SIGHUP), (KILL_AFTER, libc::SIGKILL)] {
            let until = Instant::now() + wait;
            while Instant::now() < until {
                if let Some(s) = child.try_wait()? {
                    return Ok(s);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            if child.try_wait()?.is_none() {
                signal(pid, then);
            }
        }
        child.wait()
    }

    /// A read of one descriptor: what came, the end (or an error), or
    /// nothing yet (interrupted).
    enum Got {
        Bytes(usize),
        End,
        Again,
    }

    fn read_some(fd: RawFd, buf: &mut [u8]) -> Got {
        match read(fd, buf) {
            n if n > 0 => Got::Bytes(n as usize),
            n if n < 0 && interrupted() => Got::Again,
            _ => Got::End,
        }
    }

    /// The relay's state, from Claude Code's start to its exit.
    struct Relay {
        pid: i32,
        master: RawFd,
        screen: Zeroizing<Vec<u8>>,
        /// Whether the heading has been seen: nothing more is shown.
        heading: bool,
        /// Whether anything of the screen was shown.
        relayed: bool,
        interrupts: usize,
        first_interrupt: Option<Instant>,
        /// SIGTERM or SIGHUP, when gruntas was sent one.
        ended_by: Option<libc::c_int>,
        hung_up: Option<Instant>,
        killed: bool,
        stdin_open: bool,
        master_open: bool,
        closed_at: Option<Instant>,
        ended: bool,
    }

    impl Relay {
        fn interrupt(&mut self, times: usize) {
            if times > 0 {
                self.interrupts += times;
                self.first_interrupt.get_or_insert_with(Instant::now);
            }
        }

        fn signals(&mut self, held: &Held) {
            for sig in held.take() {
                match sig {
                    libc::SIGWINCH => {
                        let ws = size();
                        // SAFETY: TIOCSWINSZ reads a winsize, on the pseudo-terminal this owns.
                        unsafe { libc::ioctl(self.master, libc::TIOCSWINSZ, &ws) };
                    }
                    // As the person's Ctrl-C.
                    libc::SIGINT => {
                        write_all(self.master, &[INTERRUPT]);
                        self.interrupt(1);
                    }
                    sig => self.ended_by = Some(sig),
                }
            }
        }

        fn keys(&mut self, buf: &mut [u8]) {
            match read_some(libc::STDIN_FILENO, buf) {
                Got::Bytes(n) => {
                    let keys = &buf[..n];
                    self.interrupt(keys.iter().filter(|k| **k == INTERRUPT).count());
                    write_all(self.master, keys);
                }
                Got::End => self.stdin_open = false,
                Got::Again => {}
            }
        }

        /// One read of Claude Code's screen, shown up to where the heading
        /// starts. Whether anything came.
        fn output(&mut self, buf: &mut [u8]) -> bool {
            let n = match read_some(self.master, buf) {
                Got::Bytes(n) => n,
                Got::End => {
                    self.master_open = false;
                    return false;
                }
                Got::Again => return true,
            };
            let chunk = &buf[..n];
            let room = self.screen.capacity() - self.screen.len();
            let start = self.screen.len();
            self.screen.extend_from_slice(&chunk[..n.min(room)]);
            if self.heading {
                return true;
            }
            // From where the heading starts, this read and every one after
            // may hold the token, and none of it is shown.
            let show = match heading_at(&self.screen) {
                Some(at) => {
                    self.heading = true;
                    &chunk[..at.saturating_sub(start).min(n)]
                }
                None => chunk,
            };
            if !show.is_empty() {
                let mut err = std::io::stderr();
                let _ = err.write_all(show).and_then(|()| err.flush());
                self.relayed = true;
            }
            if !self.heading && self.screen.len() > 2 * BEFORE_HEADING {
                let cut = self.screen.len() - BEFORE_HEADING;
                self.screen.drain(..cut);
            }
            true
        }

        /// The ways out of a Claude Code that does not end: a second
        /// Ctrl-C, a first it ignores, gruntas told to end, a screen that
        /// closed while it runs on. Hung up, then killed.
        fn way_out(&mut self) {
            if self.ended {
                return;
            }
            if !self.master_open {
                self.closed_at.get_or_insert_with(Instant::now);
            }
            let stuck = self.interrupts >= 2 || self.first_interrupt.is_some_and(|t| t.elapsed() >= GIVE_UP) || self.ended_by.is_some() || self.closed_at.is_some_and(|t| t.elapsed() >= CLOSING);
            if stuck && self.hung_up.is_none() {
                signal(self.pid, libc::SIGHUP);
                self.hung_up = Some(Instant::now());
            }
            if !self.killed && self.hung_up.is_some_and(|t| t.elapsed() >= KILL_AFTER) {
                signal(self.pid, libc::SIGKILL);
                self.killed = true;
            }
        }

        /// Relays until Claude Code has exited and what it wrote is read.
        fn run(&mut self, child: &mut Child, held: Option<&Held>) {
            let _raw = Raw::enter(libc::STDIN_FILENO);
            let mut buf = Zeroizing::new([0u8; READ]);
            loop {
                let mut fds = [
                    libc::pollfd { fd: if self.master_open { self.master } else { -1 }, events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: if self.stdin_open { libc::STDIN_FILENO } else { -1 }, events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: held.map_or(-1, Held::fd), events: libc::POLLIN, revents: 0 },
                ];
                // SAFETY: three pollfds, as the count says.
                let n = unsafe { libc::poll(fds.as_mut_ptr(), 3, if self.ended && self.master_open { 0 } else { 100 }) };
                if n < 0 && !interrupted() {
                    // Nothing more can be relayed: Claude Code is ended.
                    self.master_open = false;
                    self.stdin_open = false;
                }
                let ready = |f: &libc::pollfd| n > 0 && f.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0;
                if let Some(h) = held.filter(|_| ready(&fds[2])) {
                    self.signals(h);
                }
                if ready(&fds[1]) {
                    self.keys(&mut buf[..]);
                }
                let got = ready(&fds[0]) && self.output(&mut buf[..]);
                if !self.ended {
                    self.ended = matches!(child.try_wait(), Ok(Some(_)));
                }
                // Once Claude Code has exited (a process it left may hold
                // the terminal open), what it wrote is all read and the run
                // is over; once its screen has closed, so is the relay.
                if self.ended && (!self.master_open || !got) {
                    return;
                }
                self.way_out();
            }
        }
    }

    pub(super) fn run(mut cmd: Command) -> Result<Login, Stopped> {
        let (mut master, mut slave): (RawFd, RawFd) = (-1, -1);
        let ws = size();
        // SAFETY: openpty fills the two descriptors; no name is asked for,
        // and the terminal settings are the defaults.
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
            return super::paste::run(cmd);
        }
        // SAFETY: openpty gave both, and nothing else owns them.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // Neither end reaches Claude Code but as its stdio.
        if !flags(master.as_raw_fd(), false) || !flags(slave.as_raw_fd(), false) {
            return Err(Stopped::Failed);
        }
        let stdio = || slave.try_clone().map(Stdio::from);
        let (Ok(i), Ok(o), Ok(e)) = (stdio(), stdio(), stdio()) else { return Err(Stopped::Failed) };
        cmd.stdin(i).stdout(o).stderr(e);
        // SAFETY: between fork and exec only async-signal-safe calls: a
        // session of its own, with the pseudo-terminal (its stdin) as its
        // controlling terminal, so a Ctrl-C relayed in reaches it.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let held = Held::install();
        let spawned = cmd.spawn();
        // The command and this side hold the pseudo-terminal's other end
        // open too: closed, so its end reads as the end once Claude Code exits.
        drop(cmd);
        drop(slave);
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Stopped::NotInstalled),
            Err(_) => return Err(Stopped::Failed),
        };
        let mut r = Relay {
            pid: child.id() as i32,
            master: master.as_raw_fd(),
            screen: Zeroizing::new(Vec::with_capacity(SCREEN)),
            heading: false,
            relayed: false,
            interrupts: 0,
            first_interrupt: None,
            ended_by: None,
            hung_up: None,
            killed: false,
            stdin_open: true,
            master_open: true,
            closed_at: None,
            ended: false,
        };
        r.run(&mut child, held.as_ref());
        let status = finish(&mut child);
        if r.heading || r.relayed {
            // Claude Code's screen ends on a line of its own, the terminal
            // put back as it was: cut off at the heading, or left where a
            // Ctrl-C stopped it.
            let _ = writeln!(std::io::stderr(), "{RESET}");
        }
        if let Some(sig) = r.ended_by {
            // Told to end: as gruntas would have, now the terminal is back.
            drop(held);
            // SAFETY: raise takes any signal; its own action is back in place.
            unsafe { libc::raise(sig) };
            return Err(Stopped::Cancelled);
        }
        let status = status.map_err(|_| Stopped::Failed)?;
        let cancelled = r.interrupts > 0 || status.signal() == Some(libc::SIGINT) || status.code() == Some(130);
        match capture(&r.screen) {
            Some(login) if status.success() => Ok(login),
            _ if cancelled => Err(Stopped::Cancelled),
            _ if status.success() && !r.heading => Err(Stopped::MayBeShown),
            _ => Err(Stopped::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &[u8] = b"placeholder-shared-login-0001-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

    fn screen() -> Vec<u8> {
        let (head, tail) = TOKEN.split_at(46);
        let mut s = b"\x1b[?25l\x1b(B\x1b[2KBrowser\x1b[1Cdidn't\x1b[1Copen?\x1b[1CUse\x1b[1Cthe\x1b[1Curl\x1b[1Cbelow\r\n\
        \x1b]8;;https://example.invalid/sign-in\x07https://example.invalid/sign-in\x1b]8;;\x07\r\n\r\n\
        \x1b[32m\x1b[1mYour\x1b[1COAuth\x1b[1Ctoken\x1b[1C(valid\x1b[1Cfor\x1b[1C1\x1b[1Cyear):\x1b[22m\x1b[39m\r\n\r\n\x1b[33m"
            .to_vec();
        s.extend_from_slice(head);
        s.extend_from_slice(b"\x1b[39m\r\n\x1b[33m");
        s.extend_from_slice(tail);
        s.extend_from_slice(b"\x1b[39m\r\n\r\nStore\x1b[1Cthis\x1b[1Ctoken\x1b[1Csecurely.\r\n");
        s
    }

    #[test]
    fn lc01_the_token_is_the_token_lines_after_the_heading_and_nothing_after() {
        let s = screen();
        assert!(heading_at(&s).is_some());
        assert!(heading_at(&s[..s.len() / 3]).is_none());
        assert_eq!(capture(&s).unwrap().expose(), TOKEN);
        // With nothing between the token and the words after it, the words
        // still end it: they are not all token characters.
        let mut tight = b"Your OAuth token (valid for 1 year):\n".to_vec();
        tight.extend_from_slice(&TOKEN[..40]);
        tight.push(b'\n');
        tight.extend_from_slice(&TOKEN[40..]);
        tight.extend_from_slice(b"\nStorethistokensecurely.\n");
        assert_eq!(capture(&tight).unwrap().expose(), TOKEN);
        assert!(capture(b"Your OAuth token (valid for 1 year):\n\nStore this token securely.\n").is_none(), "no token under the heading");
        assert!(capture(&[TOKEN, b"\n"].concat()).is_none(), "no heading");
        assert!(capture(b"Your OAuth token (valid for 1 year):\n\nplaceholder-short-0002\n\nStore this token securely.\n").is_none(), "too short to be one whole");
    }

    /// Where the heading starts is on the screen as it came, escapes and
    /// all, so what comes before it in the same read is shown.
    #[test]
    fn lc03_the_heading_is_found_where_it_starts_on_the_raw_screen() {
        let s = screen();
        let at = heading_at(&s).unwrap();
        assert!(s[..at].ends_with(b"\x1b[32m\x1b[1m"), "{:?}", String::from_utf8_lossy(&s[..at]));
        assert!(s[at..].starts_with(b"Your"));
        assert!(String::from_utf8_lossy(&s[..at]).contains("https://example.invalid/sign-in"));
        assert!(!s[..at].windows(TOKEN.len()).any(|w| w == TOKEN));
        // Split by an escape, and across lines' whitespace.
        assert_eq!(heading_at(b"ab Yo\x1b[1mur\r\n OAuth\x1b[1Ctoken"), Some(3));
    }

    /// A charset designator (`ESC ( B`) is three bytes, all of them escape.
    #[test]
    fn lc03_strip_takes_out_three_byte_escapes() {
        assert_eq!(&*strip(b"a\x1b(Bb\x1b)0c\x1b#8d\x1b%Ge\x1b7f\x1b[1;2Hg"), b"abcdefg");
    }
}
