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
//! screen relayed out until it reaches the token's heading. From there
//! nothing more is shown. The token is taken from what followed as the
//! spike (LC01) found it printed: the escapes stripped, the lines after the
//! heading, and of them only the lines made entirely of token characters,
//! joined, up to the first line that is not one. Joining more runs into
//! the words after it, and the token taken is refused.
//!
//! Off Unix there is no pseudo-terminal: Claude Code runs on the person's
//! own terminal, and the token is pasted at a prompt that does not echo it.

use crate::instances::Backend;
use gruntas_client::logins::Login;
use gruntas_client::Zeroizing;
use std::path::Path;

/// The heading Claude Code prints the token under, as compared: with no
/// whitespace, which the pseudo-terminal's output drops anyway (Claude
/// Code positions its text with cursor moves).
const HEADING: &str = "YourOAuthtoken";

/// Why a run gave no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The person stopped it (Ctrl-C).
    Cancelled,
    /// It failed, or printed no token gruntas could take.
    Failed,
}

/// Runs `claude setup-token` for the account `b`, in `dir` (gruntas's own
/// directory, never a repository whose settings nobody trusted), and
/// gives the token it printed.
pub fn run(b: &Backend, dir: &Path) -> Result<Login, Stopped> {
    let mut cmd = super::auth::command(b, &["setup-token"]);
    cmd.current_dir(dir);
    imp::run(cmd)
}

/// Whether `c` can be in a token.
fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// The screen's text with every terminal escape taken out: control
/// sequences (`ESC [ … final`), operating system commands (`ESC ] … BEL` or
/// `ESC \`), and the two-byte ones.
fn strip(screen: &[u8]) -> Zeroizing<String> {
    let text = String::from_utf8_lossy(screen);
    let mut out = Zeroizing::new(String::with_capacity(text.len()));
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for c in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']' | 'P' | '_' | '^') => {
                while let Some(c) = it.next() {
                    if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether the screen so far has reached the token's heading.
fn reached_heading(screen: &[u8]) -> bool {
    let text = strip(screen);
    let squeezed: Zeroizing<String> = Zeroizing::new(text.chars().filter(|c| !c.is_whitespace()).collect());
    squeezed.contains(HEADING)
}

/// The token on `screen`: after the last heading that has one, the lines
/// made entirely of token characters, joined, from the first to the first
/// line that is not one. Blank lines between the heading and the token are
/// passed over.
fn capture(screen: &[u8]) -> Option<Login> {
    let text = strip(screen);
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_matches(|c: char| c.is_whitespace())).collect();
    let headings = lines.iter().enumerate().filter(|(_, l)| l.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains(HEADING)).map(|(i, _)| i);
    for at in headings.collect::<Vec<_>>().into_iter().rev() {
        let mut token = Zeroizing::new(String::new());
        for l in lines[at + 1..].iter().skip_while(|l| l.is_empty()) {
            if l.is_empty() || !l.chars().all(token_char) {
                break;
            }
            token.push_str(l);
        }
        if !token.is_empty() {
            return Some(Login::new(token.as_bytes().to_vec()));
        }
    }
    None
}

#[cfg(unix)]
mod imp {
    use super::{capture, reached_heading, Stopped};
    use gruntas_client::logins::Login;
    use gruntas_client::Zeroizing;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, Stdio};

    /// What of the screen before the heading is kept to find it in: the
    /// heading can arrive split across reads.
    const BEFORE_HEADING: usize = 4096;
    /// The most of the screen kept after the heading: the token and the
    /// lines around it are far smaller.
    const AFTER_HEADING: usize = 1 << 20;
    /// Ctrl-C, as raw mode passes it on.
    const INTERRUPT: u8 = 0x03;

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

    fn write_all(fd: RawFd, mut buf: &[u8]) {
        while !buf.is_empty() {
            // SAFETY: `buf` is readable for its length.
            let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
            if n <= 0 {
                if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            buf = &buf[n as usize..];
        }
    }

    pub(super) fn run(mut cmd: Command) -> Result<Login, Stopped> {
        let (mut master, mut slave): (RawFd, RawFd) = (-1, -1);
        let ws = size();
        // SAFETY: openpty fills the two descriptors; no name is asked for,
        // and the terminal settings are the defaults.
        if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
            return Err(Stopped::Failed);
        }
        // SAFETY: openpty gave both, and nothing else owns them.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // SAFETY: setting close-on-exec on a descriptor this owns.
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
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
        let spawned = cmd.spawn();
        // The command and this side hold the pseudo-terminal's other end
        // open too: closed, so its end reads as the end once Claude Code exits.
        drop(cmd);
        drop(slave);
        let Ok(mut child) = spawned else { return Err(Stopped::Failed) };
        let m = master.as_raw_fd();
        let mut screen = Zeroizing::new(Vec::new());
        let mut heading = false;
        let mut relayed = false;
        let mut interrupted = false;
        let mut stdin_open = true;
        let status;
        {
            let _raw = Raw::enter(libc::STDIN_FILENO);
            let mut buf = Zeroizing::new([0u8; 4096]);
            let mut ended = false;
            loop {
                let mut fds = [libc::pollfd { fd: m, events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: if stdin_open { libc::STDIN_FILENO } else { -1 }, events: libc::POLLIN, revents: 0 }];
                // SAFETY: two pollfds, as the count says.
                let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, if ended { 0 } else { 100 }) };
                if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    break;
                }
                let ready = |f: &libc::pollfd| n > 0 && f.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0;
                if ready(&fds[1]) {
                    let got = read(libc::STDIN_FILENO, &mut buf[..]);
                    if got <= 0 {
                        stdin_open = false;
                    } else {
                        let keys = &buf[..got as usize];
                        interrupted |= keys.contains(&INTERRUPT);
                        write_all(m, keys);
                    }
                }
                if ready(&fds[0]) {
                    let got = read(m, &mut buf[..]);
                    if got <= 0 {
                        break;
                    }
                    let chunk = &buf[..got as usize];
                    if heading {
                        let room = AFTER_HEADING.saturating_sub(screen.len());
                        screen.extend_from_slice(&chunk[..chunk.len().min(room)]);
                        continue;
                    }
                    screen.extend_from_slice(chunk);
                    if reached_heading(&screen) {
                        // This read, and every one after, may hold the
                        // token: none of it is shown.
                        heading = true;
                        continue;
                    }
                    let mut err = std::io::stderr();
                    let _ = err.write_all(chunk).and_then(|()| err.flush());
                    relayed = true;
                    if screen.len() > 2 * BEFORE_HEADING {
                        let cut = screen.len() - BEFORE_HEADING;
                        screen.drain(..cut);
                    }
                    continue;
                }
                // Nothing more to read: once Claude Code has exited (a
                // process it left may hold the terminal open), what it
                // wrote is all read and the run is over.
                if ended {
                    break;
                }
                ended = matches!(child.try_wait(), Ok(Some(_)));
            }
            status = child.wait();
        }
        if heading || relayed {
            // Claude Code's screen ends on a line of its own, with the
            // cursor it hid shown again: cut off at the heading, or left
            // where a Ctrl-C stopped it.
            let _ = writeln!(std::io::stderr(), "\x1b[?25h");
        }
        let status = status.map_err(|_| Stopped::Failed)?;
        let cancelled = interrupted || status.signal() == Some(libc::SIGINT) || status.code() == Some(130);
        match capture(&screen) {
            Some(login) if status.success() => Ok(login),
            _ if cancelled => Err(Stopped::Cancelled),
            _ => Err(Stopped::Failed),
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use super::{token_char, Stopped};
    use gruntas_client::logins::Login;
    use gruntas_client::Zeroizing;
    use std::io::{BufRead, Write};
    use std::process::Command;

    /// What Windows gives a process a Ctrl-C ended.
    const CONTROL_C_EXIT: i32 = 0xC000013A_u32 as i32;

    pub(super) fn run(mut cmd: Command) -> Result<Login, Stopped> {
        let status = cmd.status().map_err(|_| Stopped::Failed)?;
        if status.code() == Some(CONTROL_C_EXIT) {
            return Err(Stopped::Cancelled);
        }
        if !status.success() {
            return Err(Stopped::Failed);
        }
        let mut err = std::io::stderr();
        let _ = write!(err, "Paste the token Claude printed above (it is not shown): ");
        let _ = err.flush();
        let mut line = Zeroizing::new(String::new());
        let read = {
            let _quiet = echo::off();
            std::io::stdin().lock().read_line(&mut line)
        };
        let _ = writeln!(err);
        let token = line.trim();
        match read {
            Ok(_) if !token.is_empty() && token.chars().all(token_char) => Ok(Login::new(token.as_bytes().to_vec())),
            _ => Err(Stopped::Failed),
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

    #[cfg(not(windows))]
    mod echo {
        pub fn off() -> Option<()> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: &[u8] = b"\x1b[?25l\x1b[2KBrowser\x1b[1Cdidn't\x1b[1Copen?\x1b[1CUse\x1b[1Cthe\x1b[1Curl\x1b[1Cbelow\r\n\
        \x1b]8;;https://example.invalid/sign-in\x07https://example.invalid/sign-in\x1b]8;;\x07\r\n\r\n\
        \x1b[32m\x1b[1mYour\x1b[1COAuth\x1b[1Ctoken\x1b[1C(valid\x1b[1Cfor\x1b[1C1\x1b[1Cyear):\x1b[22m\x1b[39m\r\n\r\n\
        \x1b[33mplaceholder-share\x1b[39m\r\n\x1b[33md-login-0001\x1b[39m\r\n\r\n\
        Store\x1b[1Cthis\x1b[1Ctoken\x1b[1Csecurely.\r\n";

    #[test]
    fn lc01_the_token_is_the_token_lines_after_the_heading_and_nothing_after() {
        assert!(reached_heading(SCREEN));
        assert!(!reached_heading(&SCREEN[..SCREEN.len() / 3]));
        assert_eq!(capture(SCREEN).unwrap().expose(), b"placeholder-shared-login-0001");
        // With nothing between the token and the words after it, the words
        // still end it: they are not all token characters.
        let tight = b"Your OAuth token (valid for 1 year):\nplaceholder-share\nd-login-0001\nStorethistokensecurely.\n";
        assert_eq!(capture(tight).unwrap().expose(), b"placeholder-shared-login-0001");
        assert!(capture(b"Your OAuth token (valid for 1 year):\n\nStore this token securely.\n").is_none(), "no token under the heading");
        assert!(capture(b"placeholder-shared-login-0001\n").is_none(), "no heading");
    }
}
