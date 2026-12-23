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
//! So is one that was cancelled or failed after showing something as long
//! as a token (`Shown`).
//!
//! The person can always get out: a second Ctrl-C, or a first that Claude
//! Code has not ended within `GIVE_UP`, hangs up its whole session and then
//! kills it. A Ctrl-C is counted however the terminal sends it (`Keys`):
//! Claude Code may have turned an extended keyboard protocol on. SIGINT, SIGTERM and SIGHUP sent to gruntas are held for the
//! run: SIGINT is passed in as a Ctrl-C, and SIGTERM or SIGHUP end Claude
//! Code, restore the terminal and then end gruntas as they would have. A
//! change of the terminal's size is passed in.
//!
//! With no pseudo-terminal (off Unix, or one that cannot be opened),
//! Claude Code runs on the person's own terminal, where the token is shown,
//! and the token is pasted at a prompt that does not echo it. A signal that
//! ends gruntas there ends it once the echo is back.

use crate::instances::Backend;
#[cfg(any(unix, test))]
use gruntas_client::Zeroizing;
use gruntas_client::logins::Login;
use std::path::Path;

/// The heading Claude Code prints the token under, as compared: with no
/// whitespace, which the pseudo-terminal's output drops anyway (Claude
/// Code positions its text with cursor moves).
#[cfg(any(unix, test))]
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
    /// Claude Code's screen had no token heading, so all of it was shown,
    /// and a token may have been on it: it exited as done, or something as
    /// long as a token was shown before it was cancelled or failed.
    MayBeShown,
    /// It failed, or printed no token gruntas could take.
    Failed,
}

/// Runs `claude setup-token` for the account `b`, in `dir` (gruntas's own
/// directory, never a repository whose settings nobody trusted), and
/// gives the token it printed. It runs on Claude Code's own sign-in, never
/// on a token the account received (`shared_login`).
pub fn run(b: &Backend, dir: &Path) -> Result<Login, Stopped> {
    let own = Backend {
        shared_login: None,
        ..b.clone()
    };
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

/// Where a screen, read a byte at a time, is in a terminal escape.
#[cfg(any(unix, test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Escape {
    /// In none: the screen's text.
    #[default]
    Out,
    /// Just after an `ESC`.
    Start,
    /// After an intermediate byte (`ESC (`, a charset's).
    Between,
    /// In a control sequence (`ESC [ … final`).
    Control,
    /// In an operating system command or another string (`ESC ] … BEL` or
    /// `ESC \`).
    Text,
    /// In one, after an `ESC` that ends it, whatever comes next.
    TextEnd,
}

/// What a byte of the screen is.
#[cfg(any(unix, test))]
enum Seen {
    /// The screen's text.
    Char(u8),
    /// The last byte of a control sequence, which names it.
    Control(u8),
    /// Part of an escape.
    Nothing,
}

#[cfg(any(unix, test))]
impl Escape {
    /// Takes the screen's next byte. A string no terminator ends is ended
    /// as a terminal ends it, by CAN, SUB or an `ESC` that starts something
    /// else, so it never hides the heading after it. A letter right after
    /// such an `ESC` is given as text, for it may be the heading's first.
    fn next(&mut self, c: u8) -> Seen {
        let (now, seen) = match (*self, c) {
            (Escape::Text, 0x1b) => (Escape::TextEnd, Seen::Nothing),
            (_, 0x1b) => (Escape::Start, Seen::Nothing),
            (Escape::Out, _) => (Escape::Out, Seen::Char(c)),
            (_, 0x18 | 0x1a) | (Escape::Text, 0x07) | (Escape::TextEnd, b'\\') => {
                (Escape::Out, Seen::Nothing)
            }
            (Escape::Text, _) => (Escape::Text, Seen::Nothing),
            (Escape::Control, 0x40..=0x7e) => (Escape::Out, Seen::Control(c)),
            (Escape::Control, _) => (Escape::Control, Seen::Nothing),
            (_, 0x20..=0x2f) => (Escape::Between, Seen::Nothing),
            (Escape::Start | Escape::TextEnd, b'[') => (Escape::Control, Seen::Nothing),
            (Escape::Start | Escape::TextEnd, b']' | b'P' | b'_' | b'^' | b'X') => {
                (Escape::Text, Seen::Nothing)
            }
            (Escape::TextEnd, _) => (Escape::Out, Seen::Char(c)),
            (Escape::Start | Escape::Between, _) => (Escape::Out, Seen::Nothing),
        };
        *self = now;
        seen
    }
}

/// Each byte of the screen's text, with where it is on the screen, every
/// terminal escape left out.
#[cfg(any(unix, test))]
fn scan(screen: &[u8], mut keep: impl FnMut(usize, u8)) {
    let mut escape = Escape::default();
    for (i, &c) in screen.iter().enumerate() {
        if let Seen::Char(c) = escape.next(c) {
            keep(i, c);
        }
    }
}

/// What parts a character of the screen from the one before it.
#[cfg(any(unix, test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Gap {
    #[default]
    None,
    /// Space on the line, or a line drawn over.
    Space,
    /// One line's end: a long word may be wrapped over it.
    Line,
    /// An empty line.
    Blank,
}

/// Whether what the person was shown may have held a token: `SHORTEST`
/// token characters in a row, with the letters and digits a token has (a
/// rule drawn in dashes has none), a wrapped line joined to the next,
/// outside a URL. A URL goes on over a line's end only from a line that
/// filled the terminal: the line after a shorter one may be the token.
/// Read as it is shown, keeping none of it.
#[cfg(any(unix, test))]
#[derive(Default)]
struct Shown {
    escape: Escape,
    gap: Gap,
    /// The two characters before, which a URL's `://` is known by.
    last: [u8; 2],
    /// The word is a URL from here on.
    url: bool,
    /// The token characters in a row so far.
    run: usize,
    /// Of them, the letters and digits.
    letters: usize,
    /// How wide the terminal is, in columns.
    width: usize,
    /// The column the next character is drawn at.
    column: usize,
    /// The furthest the line was drawn to.
    reach: usize,
    /// Whether the line before was drawn to the terminal's edge.
    filled: bool,
    /// The number a control sequence gives, so far.
    number: usize,
    /// One was as long as a token.
    long: bool,
}

#[cfg(any(unix, test))]
impl Shown {
    fn add(&mut self, shown: &[u8]) {
        for &c in shown {
            let seen = self.escape.next(c);
            if self.escape == Escape::Control {
                self.number = if c.is_ascii_digit() {
                    self.number
                        .saturating_mul(10)
                        .saturating_add(usize::from(c - b'0'))
                } else {
                    0
                };
            }
            match seen {
                Seen::Char(b'\n') => self.line(),
                // The next line, by a cursor move too.
                Seen::Control(b'B') => self.line(),
                Seen::Control(b'E' | b'H' | b'f') => {
                    self.line();
                    self.column = 0;
                }
                Seen::Char(c) if c.is_ascii_whitespace() || c.is_ascii_control() => {
                    self.column = if c == b'\r' { 0 } else { self.column + 1 };
                    self.space();
                }
                Seen::Control(c @ (b'A' | b'C' | b'D' | b'F' | b'G')) => {
                    let by = self.number.max(1);
                    self.column = match c {
                        b'C' => self.column.saturating_add(by),
                        b'D' => self.column.saturating_sub(by),
                        b'G' => by - 1,
                        b'F' => 0,
                        _ => self.column,
                    };
                    self.space();
                }
                Seen::Char(c) => self.char(c),
                Seen::Control(_) | Seen::Nothing => {}
            }
        }
    }

    fn line(&mut self) {
        self.gap = if matches!(self.gap, Gap::Line | Gap::Blank) {
            Gap::Blank
        } else {
            Gap::Line
        };
        // The terminal itself may have wrapped it, over more than one row.
        self.filled = self.width > 0 && self.reach > 0 && self.reach.is_multiple_of(self.width);
        self.reach = 0;
    }

    fn space(&mut self) {
        if self.gap == Gap::None {
            self.gap = Gap::Space;
        }
    }

    fn char(&mut self, c: u8) {
        if matches!(self.gap, Gap::Space | Gap::Blank)
            || (self.gap == Gap::Line && self.url && !self.filled)
        {
            (self.run, self.letters, self.url, self.last) = (0, 0, false, [0; 2]);
        }
        self.gap = Gap::None;
        // A character's later bytes in UTF-8 take no column.
        if c & 0xc0 != 0x80 {
            self.column += 1;
            self.reach = self.reach.max(self.column);
        }
        self.url |= self.last == *b":/" && c == b'/';
        self.last = [self.last[1], c];
        (self.run, self.letters) = if token_byte(c) {
            (
                self.run + 1,
                self.letters + usize::from(c.is_ascii_alphanumeric()),
            )
        } else {
            (0, 0)
        };
        self.long |= !self.url && self.run >= SHORTEST && self.letters * 2 >= SHORTEST;
    }
}

/// The person's keystrokes, read for each Ctrl-C however the terminal
/// sends it: the byte 0x03, or, with the kitty keyboard protocol or
/// modifyOtherKeys on, a sequence of its own (`ESC [ 99 ; 5 u`,
/// `ESC [ 27 ; 5 ; 99 ~`), which can come split across reads.
#[cfg(any(unix, test))]
#[derive(Default)]
struct Keys {
    /// The control sequence so far, from its `ESC`. Empty in none.
    sequence: Vec<u8>,
}

#[cfg(any(unix, test))]
impl Keys {
    /// The most of a sequence kept: a Ctrl-C's is far shorter.
    const LONGEST: usize = 64;

    /// How many times `keys` presses Ctrl-C.
    fn interrupts(&mut self, keys: &[u8]) -> usize {
        let mut times = 0;
        for &k in keys {
            match (self.sequence.len(), k) {
                (_, 0x03) => {
                    times += 1;
                    self.sequence.clear();
                }
                (_, 0x1b) => {
                    self.sequence.clear();
                    self.sequence.push(k);
                }
                (0, _) => {}
                (1, b'[') => self.sequence.push(k),
                (2..Self::LONGEST, 0x30..=0x3f) => self.sequence.push(k),
                (n, _) => {
                    times += usize::from(n > 1 && Self::ctrl_c(&self.sequence[2..], k));
                    self.sequence.clear();
                }
            }
        }
        times
    }

    /// Whether a control sequence is a Ctrl-C pressed or repeated, not
    /// released. Other modifiers with it (a lock's too) leave it one, as
    /// they leave the byte.
    fn ctrl_c(parameters: &[u8], last: u8) -> bool {
        let parameters = std::str::from_utf8(parameters).unwrap_or_default();
        let field = |at: usize, sub: usize| {
            parameters
                .split(';')
                .nth(at)?
                .split(':')
                .nth(sub)?
                .parse::<u32>()
                .ok()
        };
        let c = |key: Option<u32>| matches!(key, Some(67 | 99));
        let key = match last {
            // The key, or the one in its place on a layout with no `c`.
            b'u' => c(field(0, 0)) || c(field(0, 2)),
            b'~' => field(0, 0) == Some(27) && c(field(2, 0)),
            _ => false,
        };
        let control = field(1, 0).is_some_and(|m| m.saturating_sub(1) & 4 != 0);
        key && control && field(1, 1) != Some(3)
    }
}

/// The screen's text, escapes taken out.
#[cfg(any(unix, test))]
fn strip(screen: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(screen.len()));
    scan(screen, |_, c| out.push(c));
    out
}

/// Where on `screen` the token's heading starts: the offset of its first
/// byte, escapes and whitespace passed over. None before it is all there.
#[cfg(any(unix, test))]
fn heading_at(screen: &[u8]) -> Option<usize> {
    let mut squeezed = Zeroizing::new(Vec::with_capacity(screen.len()));
    let mut at = Vec::with_capacity(screen.len());
    scan(screen, |i, c| {
        if !c.is_ascii_whitespace() {
            squeezed.push(c);
            at.push(i);
        }
    });
    squeezed
        .windows(HEADING.len())
        .position(|w| w == HEADING)
        .map(|p| at[p])
}

/// Whether the line holds the heading, its whitespace passed over.
#[cfg(any(unix, test))]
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
#[cfg(any(unix, test))]
fn capture(screen: &[u8]) -> Option<Login> {
    let text = strip(screen);
    let lines: Vec<&[u8]> = text
        .split(|c| *c == b'\n')
        .map(<[u8]>::trim_ascii)
        .collect();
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
    use super::{Stopped, sane};
    use gruntas_client::Zeroizing;
    use gruntas_client::logins::Login;
    use std::io::Write;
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

    pub(super) fn run(cmd: Command) -> Result<Login, Stopped> {
        let person = Person::here();
        let got = asked(cmd, &person);
        person.end();
        got
    }

    fn asked(mut cmd: Command, person: &Person) -> Result<Login, Stopped> {
        let status = person.runs(&mut cmd);
        if person.told_to_end() {
            return Err(Stopped::Cancelled);
        }
        let status = match status {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Stopped::NotInstalled);
            }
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
        let Some(_quiet) = Quiet::on() else {
            let _ = writeln!(
                err,
                "This terminal can't hide what is pasted into it, so the token isn't asked for here."
            );
            return Err(Stopped::Failed);
        };
        let _ = writeln!(
            err,
            "Paste the token Claude printed above, then press Enter on an empty line. What you paste is not shown."
        );
        let _ = err.flush();
        let token = read_token(person);
        let _ = writeln!(err);
        match token {
            Some(mut t) if sane(&t) => Ok(Login::new(std::mem::take(&mut *t))),
            _ => Err(Stopped::Failed),
        }
    }

    /// The most pasted that is kept, held from the start so it never moves
    /// (and leaves no copy behind where it was).
    const MOST: usize = 4096;

    /// The lines pasted, joined, up to an empty one: a token copied from a
    /// wrapped screen comes as more than one. Empty lines before the first
    /// are passed over.
    pub(super) struct Pasted {
        token: Zeroizing<Vec<u8>>,
        line: Zeroizing<Vec<u8>>,
    }

    impl Pasted {
        pub(super) fn new() -> Pasted {
            Pasted {
                token: Zeroizing::new(Vec::with_capacity(MOST)),
                line: Zeroizing::new(Vec::with_capacity(MOST)),
            }
        }

        /// Whether that was all of it.
        pub(super) fn add(&mut self, read: &[u8]) -> bool {
            for &c in read {
                if c == b'\n' {
                    if self.line.trim_ascii().is_empty() && !self.token.is_empty() {
                        return true;
                    }
                    self.end_line();
                } else if self.token.len() + self.line.len() < MOST {
                    self.line.push(c);
                } else {
                    // Far longer than a token: none.
                    self.token.clear();
                    self.line.clear();
                    return true;
                }
            }
            false
        }

        fn end_line(&mut self) {
            self.token.extend_from_slice(self.line.trim_ascii());
            self.line.clear();
        }

        /// What was pasted, a last line with no Enter after it too.
        pub(super) fn all(mut self) -> Zeroizing<Vec<u8>> {
            self.end_line();
            self.token
        }
    }

    /// The token pasted, read past the standard library's own buffer, which
    /// would keep it. None when gruntas was told to end, or nothing can be read.
    fn read_token(person: &Person) -> Option<Zeroizing<Vec<u8>>> {
        let mut pasted = Pasted::new();
        let mut buf = Zeroizing::new([0u8; 1024]);
        loop {
            match person.read(&mut buf[..])? {
                0 => return Some(pasted.all()),
                n if pasted.add(&buf[..n]) => return Some(pasted.all()),
                _ => {}
            }
        }
    }

    #[cfg(unix)]
    mod person {
        use super::super::imp::{GIVE_UP, Held, RESET, interrupted, raise, read};
        use std::cell::Cell;
        use std::io::Write;
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, ExitStatus};
        use std::time::{Duration, Instant};

        fn settings() -> Option<libc::termios> {
            // SAFETY: a termios is plain data, filled by tcgetattr.
            let mut was: libc::termios = unsafe { std::mem::zeroed() };
            // SAFETY: stdin is a descriptor; tcgetattr fails on one that is no terminal.
            (unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut was) } == 0).then_some(was)
        }

        /// The person at the terminal, from Claude Code's start to the end
        /// of the prompt, the signals that would end gruntas held: a Ctrl-C
        /// while Claude Code runs stops it alone, and one at the prompt ends
        /// gruntas only once the terminal is as it was.
        pub struct Person {
            held: Option<Held>,
            was: Option<libc::termios>,
            ended_by: Cell<Option<libc::c_int>>,
        }

        impl Person {
            pub fn here() -> Person {
                Person {
                    held: Held::install(),
                    was: settings(),
                    ended_by: Cell::new(None),
                }
            }

            /// Runs Claude Code to its exit. A SIGTERM or SIGHUP sent to
            /// gruntas meanwhile is passed on to it, and it is killed when
            /// it has not ended within `GIVE_UP`. Claude Code alone: it is
            /// in gruntas's own process group here.
            pub fn runs(&self, cmd: &mut Command) -> std::io::Result<ExitStatus> {
                let mut child = cmd.spawn()?;
                let pid = child.id() as i32;
                let (mut told, mut killed) = (None, false);
                loop {
                    let ended = child.try_wait();
                    if !matches!(ended, Ok(None)) {
                        // One a signal ended could not put back what its
                        // screen set. The terminal may still be raw: `\r` too.
                        if !matches!(ended, Ok(Some(s)) if s.signal().is_none()) {
                            let _ = write!(std::io::stderr(), "{RESET}\r\n");
                        }
                        return ended.map(|s| s.expect("not none, as matched above"));
                    }
                    if self.taken(&[libc::SIGTERM, libc::SIGHUP])
                        && let Some(sig) = self.ended_by.get()
                    {
                        // SAFETY: kill takes any pid and signal. The child was running a moment
                        // ago and is not waited for (only with SIGCHLD ignored could its pid be free).
                        unsafe { libc::kill(pid, sig) };
                        told.get_or_insert_with(Instant::now);
                    }
                    if !killed && told.is_some_and(|t| t.elapsed() >= GIVE_UP) {
                        killed = child.kill().is_ok();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }

            /// Claude Code is done: the terminal put back as it was before
            /// it, and whether gruntas was sent a SIGTERM or SIGHUP
            /// meanwhile. A Ctrl-C was Claude Code's.
            pub fn told_to_end(&self) -> bool {
                if let Some(was) = &self.was {
                    // SAFETY: the terminal's own settings, read in `here`.
                    unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, was) };
                }
                self.taken(&[libc::SIGTERM, libc::SIGHUP]) || self.ended_by.get().is_some()
            }

            fn taken(&self, ending: &[libc::c_int]) -> bool {
                let sig = self
                    .held
                    .as_ref()
                    .and_then(|h| h.take().into_iter().rfind(|s| ending.contains(s)));
                if sig.is_some() {
                    self.ended_by.set(sig);
                }
                sig.is_some()
            }

            /// Reads what is typed: 0 at its end, none on an error or a
            /// signal that ends gruntas.
            pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
                loop {
                    let mut fds = [
                        libc::pollfd {
                            fd: libc::STDIN_FILENO,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: self.held.as_ref().map_or(-1, Held::fd),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    // SAFETY: two pollfds, as the count says.
                    let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                    if n < 0 && !interrupted() {
                        return None;
                    }
                    if self.taken(&[libc::SIGINT, libc::SIGTERM, libc::SIGHUP]) {
                        return None;
                    }
                    if n > 0 && fds[0].revents != 0 {
                        match read(libc::STDIN_FILENO, buf) {
                            n if n >= 0 => return Some(n as usize),
                            _ if interrupted() => {}
                            _ => return None,
                        }
                    }
                }
            }

            /// Ends gruntas by the signal it was sent, if it was, with the
            /// signals' own actions back.
            pub fn end(self) {
                let since = self.held.and_then(Held::end);
                if let Some(sig) = self.ended_by.get().or(since) {
                    raise(sig);
                }
            }
        }

        /// The terminal's echo off. Put back when dropped, with what was
        /// typed and not read thrown away: it may be part of a token.
        pub struct Quiet(libc::termios);

        impl Quiet {
            pub fn on() -> Option<Quiet> {
                let was = settings()?;
                let mut quiet = was;
                quiet.c_lflag &= !(libc::ECHO | libc::ECHONL);
                // SAFETY: stdin is a terminal, `quiet` a valid termios.
                (unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet) } == 0)
                    .then_some(Quiet(was))
            }
        }

        impl Drop for Quiet {
            fn drop(&mut self) {
                // SAFETY: the terminal's own settings, read in `on`.
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.0) };
            }
        }
    }

    #[cfg(windows)]
    mod person {
        use core::ffi::c_void;
        use gruntas_client::Zeroizing;
        use std::sync::atomic::{AtomicU32, Ordering};

        const STD_INPUT_HANDLE: u32 = -10i32 as u32;
        const ENABLE_PROCESSED_INPUT: u32 = 0x1;
        const ENABLE_LINE_INPUT: u32 = 0x2;
        const ENABLE_ECHO_INPUT: u32 = 0x4;
        /// Ctrl-Z, a console's end of input at a line's start.
        const END: u16 = 0x1a;
        type Handler = extern "system" fn(u32) -> i32;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(which: u32) -> *mut c_void;
            fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
            fn FlushConsoleInputBuffer(console: *mut c_void) -> i32;
            fn SetConsoleCtrlHandler(handler: Option<Handler>, add: i32) -> i32;
            fn ReadConsoleW(
                console: *mut c_void,
                buf: *mut c_void,
                most: u32,
                read: *mut u32,
                control: *const c_void,
            ) -> i32;
        }

        /// The person at the console, which a Ctrl-C ends gruntas on.
        pub struct Person;

        impl Person {
            pub fn here() -> Person {
                Person
            }

            pub fn runs(
                &self,
                cmd: &mut std::process::Command,
            ) -> std::io::Result<std::process::ExitStatus> {
                cmd.status()
            }

            pub fn told_to_end(&self) -> bool {
                false
            }

            /// Reads what is typed: 0 at its end, none on an error. What is
            /// not ASCII is in no token, and read as `?`.
            pub fn read(&self, buf: &mut [u8]) -> Option<usize> {
                let mut wide = Zeroizing::new([0u16; 512]);
                let most = wide.len().min(buf.len());
                let mut n = 0;
                // SAFETY: the process's own console, and a buffer writable for `most`.
                if unsafe {
                    ReadConsoleW(
                        GetStdHandle(STD_INPUT_HANDLE),
                        wide.as_mut_ptr().cast(),
                        most as u32,
                        &mut n,
                        core::ptr::null(),
                    )
                } == 0
                {
                    return None;
                }
                let read = &wide[..(n as usize).min(most)];
                if read.first() == Some(&END) {
                    return Some(0);
                }
                for (to, c) in buf.iter_mut().zip(read) {
                    *to = u8::try_from(*c).ok().filter(u8::is_ascii).unwrap_or(b'?');
                }
                Some(read.len())
            }

            pub fn end(self) {}
        }

        /// The console's mode before the echo went off.
        static WAS: AtomicU32 = AtomicU32::new(0);

        /// The console as it was, what was typed and not read thrown away:
        /// it may be part of a token.
        fn put_back() {
            // SAFETY: the process's own stdin handle, and the mode it had.
            unsafe {
                let h = GetStdHandle(STD_INPUT_HANDLE);
                FlushConsoleInputBuffer(h);
                SetConsoleMode(h, WAS.load(Ordering::SeqCst));
            }
        }

        /// A Ctrl-C, or the console closing: the echo is put back, and
        /// gruntas then ends as it would have.
        extern "system" fn going(_: u32) -> i32 {
            put_back();
            0
        }

        /// The console's echo off, put back when dropped and when a Ctrl-C
        /// ends gruntas.
        pub struct Quiet;

        impl Quiet {
            pub fn on() -> Option<Quiet> {
                let mut mode = 0;
                // SAFETY: the process's own stdin handle, a mode written by
                // the call, and a handler that lives as long as the process.
                unsafe {
                    let h = GetStdHandle(STD_INPUT_HANDLE);
                    if GetConsoleMode(h, &mut mode) == 0 {
                        return None;
                    }
                    WAS.store(mode, Ordering::SeqCst);
                    SetConsoleCtrlHandler(Some(going), 1);
                    let quiet = Quiet;
                    let hidden =
                        (mode & !ENABLE_ECHO_INPUT) | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT;
                    (SetConsoleMode(h, hidden) != 0).then_some(quiet)
                }
            }
        }

        impl Drop for Quiet {
            fn drop(&mut self) {
                put_back();
                // SAFETY: the handler added in `on`.
                unsafe { SetConsoleCtrlHandler(Some(going), 0) };
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    mod person {
        /// Nobody: there is no terminal to ask at.
        pub struct Person;

        impl Person {
            pub fn here() -> Person {
                Person
            }

            pub fn runs(
                &self,
                cmd: &mut std::process::Command,
            ) -> std::io::Result<std::process::ExitStatus> {
                cmd.status()
            }

            pub fn told_to_end(&self) -> bool {
                false
            }

            pub fn read(&self, _: &mut [u8]) -> Option<usize> {
                None
            }

            pub fn end(self) {}
        }

        pub struct Quiet;

        impl Quiet {
            pub fn on() -> Option<Quiet> {
                None
            }
        }
    }

    use person::{Person, Quiet};
}

#[cfg(not(unix))]
mod imp {
    pub(super) use super::paste::run;
}

#[cfg(unix)]
mod imp {
    use super::{Keys, Shown, Stopped, capture, heading_at};
    use gruntas_client::Zeroizing;
    use gruntas_client::logins::Login;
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
    pub(super) const GIVE_UP: Duration = Duration::from_secs(3);
    /// How long a hung-up session has before it is killed.
    const KILL_AFTER: Duration = Duration::from_secs(1);
    /// How long Claude Code has to exit once its screen has closed, and how
    /// long what it left running can keep the screen open once it has exited.
    const CLOSING: Duration = Duration::from_secs(2);
    /// What puts the person's terminal back as Claude Code's screen may
    /// have left it, its own "off" never relayed after the heading: colours
    /// and styles, bracketed paste, focus reports, the kitty keyboard and
    /// modifyOtherKeys, mouse reports, a synchronized update left open, and
    /// the cursor shown.
    pub(super) const RESET: &str = "\x1b[?2026l\x1b[0m\x1b[?2004l\x1b[?1004l\x1b[<u\x1b[>4;0m\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25h";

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
            let (read, write) =
                unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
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
            Some(Held {
                read,
                _write: write,
                was,
                _one: one,
            })
        }

        pub(super) fn fd(&self) -> RawFd {
            self.read.as_raw_fd()
        }

        /// The signals told since last asked.
        pub(super) fn take(&self) -> Vec<libc::c_int> {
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

    impl Held {
        fn restore(&mut self) {
            for (sig, old) in self.was.drain(..) {
                // SAFETY: the action the signal had, read in `install`.
                unsafe { libc::sigaction(sig, &old, std::ptr::null_mut()) };
            }
        }

        /// The signals put back as they were, and the SIGTERM or SIGHUP
        /// held that nobody took. Looked for once they are back, so one
        /// sent at any time is either here or acted on gruntas.
        pub(super) fn end(mut self) -> Option<libc::c_int> {
            self.restore();
            self.take()
                .into_iter()
                .rfind(|s| matches!(*s, libc::SIGTERM | libc::SIGHUP))
        }
    }

    /// Ends gruntas by a signal that was held, its own action back in place.
    pub(super) fn raise(sig: libc::c_int) {
        // SAFETY: raise takes any signal.
        unsafe { libc::raise(sig) };
    }

    impl Drop for Held {
        fn drop(&mut self) {
            self.restore();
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
            if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0
                && ws.ws_col > 0
                && ws.ws_row > 0
            {
                return ws;
            }
        }
        libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }

    pub(super) fn read(fd: RawFd, buf: &mut [u8]) -> isize {
        // SAFETY: `buf` is writable for its length.
        unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) }
    }

    pub(super) fn interrupted() -> bool {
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
        /// Whether what was shown may have held a token.
        shown: Shown,
        keys: Keys,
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
        ended_at: Option<Instant>,
    }

    impl Relay {
        /// The relay of the Claude Code `pid`, on the pseudo-terminal
        /// `master`, `width` columns wide.
        fn new(pid: i32, master: RawFd, width: usize) -> Relay {
            Relay {
                pid,
                master,
                screen: Zeroizing::new(Vec::with_capacity(SCREEN)),
                heading: false,
                relayed: false,
                shown: Shown {
                    width,
                    ..Shown::default()
                },
                keys: Keys::default(),
                interrupts: 0,
                first_interrupt: None,
                ended_by: None,
                hung_up: None,
                killed: false,
                stdin_open: true,
                master_open: true,
                closed_at: None,
                ended: false,
                ended_at: None,
            }
        }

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
                        self.shown.width = ws.ws_col.into();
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
                    let times = self.keys.interrupts(keys);
                    self.interrupt(times);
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
                self.shown.add(show);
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
            let stuck = self.interrupts >= 2
                || self.first_interrupt.is_some_and(|t| t.elapsed() >= GIVE_UP)
                || self.ended_by.is_some()
                || self.closed_at.is_some_and(|t| t.elapsed() >= CLOSING);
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
            let _raw = if self.stdin_open {
                Raw::enter(libc::STDIN_FILENO)
            } else {
                None
            };
            let mut buf = Zeroizing::new([0u8; READ]);
            loop {
                let had_ended = self.ended;
                let mut fds = [
                    libc::pollfd {
                        fd: if self.master_open { self.master } else { -1 },
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: if self.stdin_open {
                            libc::STDIN_FILENO
                        } else {
                            -1
                        },
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: held.map_or(-1, Held::fd),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: three pollfds, as the count says.
                let n = unsafe {
                    libc::poll(
                        fds.as_mut_ptr(),
                        3,
                        if self.ended && self.master_open {
                            0
                        } else {
                            100
                        },
                    )
                };
                if n < 0 && !interrupted() {
                    // Nothing more can be relayed: Claude Code is ended.
                    self.master_open = false;
                    self.stdin_open = false;
                }
                let ready = |f: &libc::pollfd| {
                    n > 0 && f.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
                };
                if let Some(h) = held.filter(|_| ready(&fds[2])) {
                    self.signals(h);
                }
                if ready(&fds[1]) {
                    self.keys(&mut buf[..]);
                }
                let got = ready(&fds[0]) && self.output(&mut buf[..]);
                if !self.ended {
                    // An error is an exit too: there is no such child any
                    // more (SIGCHLD ignored where gruntas was started, and
                    // so its status dropped), and its pid may be another's.
                    self.ended = !matches!(child.try_wait(), Ok(None));
                    self.ended_at = self.ended.then(Instant::now);
                }
                // Once its screen has closed, or Claude Code had exited
                // before this pass found nothing more of it to read, the run
                // is over. A process it left may hold the screen open and
                // write on: it is read for `CLOSING` at most.
                let read_out = had_ended && n >= 0 && !got;
                if self.ended
                    && (!self.master_open
                        || read_out
                        || self.ended_at.is_some_and(|t| t.elapsed() >= CLOSING))
                {
                    return;
                }
                self.way_out();
            }
        }
    }

    pub(super) fn run(mut cmd: Command) -> Result<Login, Stopped> {
        let (mut master, mut slave): (RawFd, RawFd) = (-1, -1);
        // Mutable, and so are the null settings: macOS's openpty takes both so.
        let mut ws = size();
        // SAFETY: openpty fills the two descriptors; no name is asked for,
        // and the terminal settings are the defaults.
        if unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut ws,
            )
        } != 0
        {
            return super::paste::run(cmd);
        }
        // SAFETY: openpty gave both, and nothing else owns them.
        let (master, slave) =
            unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        // Neither end reaches Claude Code but as its stdio.
        if !flags(master.as_raw_fd(), false) || !flags(slave.as_raw_fd(), false) {
            return Err(Stopped::Failed);
        }
        let stdio = || slave.try_clone().map(Stdio::from);
        let (Ok(i), Ok(o), Ok(e)) = (stdio(), stdio(), stdio()) else {
            return Err(Stopped::Failed);
        };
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Stopped::NotInstalled);
            }
            Err(_) => return Err(Stopped::Failed),
        };
        let mut r = Relay::new(child.id() as i32, master.as_raw_fd(), ws.ws_col.into());
        r.run(&mut child, held.as_ref());
        let status = finish(&mut child);
        if r.heading || r.relayed {
            // Claude Code's screen ends on a line of its own, the terminal
            // put back as it was: cut off at the heading, or left where a
            // Ctrl-C stopped it.
            let _ = writeln!(std::io::stderr(), "{RESET}");
        }
        // Told to end, during the run or since: as gruntas would have, now
        // the terminal is back.
        let since = held.and_then(Held::end);
        if let Some(sig) = r.ended_by.or(since) {
            raise(sig);
            return Err(Stopped::Cancelled);
        }
        // None when it could not be had: never a success.
        let status = status.ok();
        let done = status.is_some_and(|s| s.success());
        let cancelled = r.interrupts > 0
            || status.is_some_and(|s| s.signal() == Some(libc::SIGINT) || s.code() == Some(130));
        match capture(&r.screen) {
            Some(login) if done => Ok(login),
            _ if !r.heading && r.shown.long => Err(Stopped::MayBeShown),
            _ if cancelled => Err(Stopped::Cancelled),
            _ if done && !r.heading => Err(Stopped::MayBeShown),
            _ => Err(Stopped::Failed),
        }
    }

    /// A relay past the heading, so none of it is shown, that leaves the
    /// test's own terminal alone, of a Claude Code that exits at once.
    #[cfg(test)]
    fn past_the_heading(screen: RawFd) -> (Relay, Child) {
        let child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let mut r = Relay::new(child.id() as i32, screen, 80);
        r.heading = true;
        r.stdin_open = false;
        (r, child)
    }

    /// A process Claude Code leaves writing on its screen, which is never
    /// read out, holds the run open for `CLOSING` and no longer.
    #[cfg(test)]
    #[test]
    fn lc03_a_screen_written_on_after_the_exit_is_read_for_a_while_only() {
        // Far more than is read in that time, and always there to read
        // (macOS's poll knows nothing of /dev/zero).
        let path =
            std::env::temp_dir().join(format!("gruntas-setup-token-screen-{}", std::process::id()));
        let screen = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        screen.set_len(1 << 40).unwrap();
        let (mut r, mut child) = past_the_heading(screen.as_raw_fd());
        let started = Instant::now();
        r.run(&mut child, None);
        assert!(r.ended && r.master_open && started.elapsed() >= CLOSING);
        assert!(child.wait().unwrap().success());
    }

    /// What Claude Code wrote before it exited is read to its end, with its
    /// screen still held open.
    #[cfg(test)]
    #[test]
    fn lc03_what_was_written_before_the_exit_is_all_read() {
        let (screen, mut claude) = std::io::pipe().unwrap();
        let wrote = [b'a'; READ + 7];
        claude.write_all(&wrote).unwrap();
        let (mut r, mut child) = past_the_heading(screen.as_raw_fd());
        child.wait().unwrap();
        r.run(&mut child, None);
        assert!(r.master_open && *r.screen == wrote);
    }
}

#[cfg(all(unix, test))]
#[path = "../../tests/common/terminal.rs"]
mod terminal;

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
        assert!(
            capture(b"Your OAuth token (valid for 1 year):\n\nStore this token securely.\n")
                .is_none(),
            "no token under the heading"
        );
        assert!(capture(&[TOKEN, b"\n"].concat()).is_none(), "no heading");
        assert!(capture(b"Your OAuth token (valid for 1 year):\n\nplaceholder-short-0002\n\nStore this token securely.\n").is_none(), "too short to be one whole");
    }

    /// Where the heading starts is on the screen as it came, escapes and
    /// all, so what comes before it in the same read is shown.
    #[test]
    fn lc03_the_heading_is_found_where_it_starts_on_the_raw_screen() {
        let s = screen();
        let at = heading_at(&s).unwrap();
        assert!(
            s[..at].ends_with(b"\x1b[32m\x1b[1m"),
            "{:?}",
            String::from_utf8_lossy(&s[..at])
        );
        assert!(s[at..].starts_with(b"Your"));
        assert!(String::from_utf8_lossy(&s[..at]).contains("https://example.invalid/sign-in"));
        assert!(!s[..at].windows(TOKEN.len()).any(|w| w == TOKEN));
        // Split by an escape, and across lines' whitespace.
        assert_eq!(heading_at(b"ab Yo\x1b[1mur\r\n OAuth\x1b[1Ctoken"), Some(3));
    }

    /// A charset designator (`ESC ( B`) is three bytes, all of them escape.
    #[test]
    fn lc03_strip_takes_out_three_byte_escapes() {
        assert_eq!(
            &*strip(b"a\x1b(Bb\x1b)0c\x1b#8d\x1b%Ge\x1b7f\x1b[1;2Hg"),
            b"abcdefg"
        );
    }

    /// A string nothing ends does not hide the heading: CAN, SUB and an
    /// `ESC` that starts something else end it, as they do on a terminal.
    #[test]
    fn lc03_an_unterminated_string_never_hides_the_heading() {
        for end in [
            "\x18",
            "\x1a",
            "\x1b[1m",
            "\x1b",
            "\x1b]0;title\x07",
            "\x1b\\",
            "\x07",
        ] {
            for start in ["\x1b]0;a title", "\x1bPq", "\x1b_x"] {
                let s = format!(
                    "{start}{end}Your OAuth token (valid for 1 year):\r\n\r\n{}\r\n",
                    String::from_utf8_lossy(TOKEN)
                );
                assert!(heading_at(s.as_bytes()).is_some(), "{s:?}");
                assert_eq!(capture(s.as_bytes()).unwrap().expose(), TOKEN, "{s:?}");
            }
        }
        // An `ESC` that comes last waits for the byte after it.
        assert_eq!(&*strip(b"a\x1b]0;title\x1b"), b"a");
        assert_eq!(&*strip(b"a\x1b]0;title\x1b\\b"), b"ab");
        assert_eq!(&*strip(b"a\x1b]0;title\x1b[1mb"), b"ab");
    }

    #[test]
    fn lc03_a_ctrl_c_is_counted_however_the_terminal_sends_it() {
        let count = |keys: &[u8]| Keys::default().interrupts(keys);
        for once in [
            "\x03",
            "\x1b[99;5u",
            "\x1b[99;5:1u",
            "\x1b[99;5:2u",
            "\x1b[99;69u",
            "\x1b[99;133:1u",
            "\x1b[99:67;6u",
            "\x1b[1089::99;5u",
            "\x1b[27;5;99~",
        ] {
            assert_eq!(count(once.as_bytes()), 1, "{once:?}");
            assert_eq!(count(once.repeat(2).as_bytes()), 2, "{once:?}");
            // Split across reads, wherever it is.
            let mut keys = Keys::default();
            assert_eq!(
                once.as_bytes()
                    .iter()
                    .map(|k| keys.interrupts(&[*k]))
                    .sum::<usize>(),
                1,
                "{once:?}"
            );
            for at in 0..once.len() {
                let mut keys = Keys::default();
                assert_eq!(
                    keys.interrupts(&once.as_bytes()[..at])
                        + keys.interrupts(&once.as_bytes()[at..]),
                    1,
                    "{once:?} at {at}"
                );
            }
        }
        // Its release, a plain c, Alt-C, another key, what only looks like one.
        for none in [
            "\x1b[99;5:3u",
            "\x1b[99u",
            "\x1b[99;1u",
            "\x1b[99;3u",
            "\x1b[98;5u",
            "\x1b[27;5;98~",
            "\x1b[27;1;99~",
            "\x1b[99;5~",
            "99;5u",
            "\x1b[A",
            "c",
        ] {
            assert_eq!(count(none.as_bytes()), 0, "{none:?}");
        }
        assert_eq!(
            count(format!("\x1b[{}\x1b[99;5u", "9".repeat(500)).as_bytes()),
            1,
            "a sequence that never ends holds nothing back"
        );
    }

    #[test]
    fn lc03_what_was_shown_is_known_to_be_as_long_as_a_token() {
        let long = |shown: &[u8]| {
            let mut whole = Shown {
                width: 80,
                ..Shown::default()
            };
            whole.add(shown);
            let mut split = Shown {
                width: 80,
                ..Shown::default()
            };
            shown.iter().for_each(|c| split.add(&[*c]));
            assert_eq!(whole.long, split.long, "however it is read");
            whole.long
        };
        let token = String::from_utf8_lossy(TOKEN);
        let (head, tail) = token.split_at(46);
        assert!(long(format!("Token: {token}\r\n").as_bytes()));
        assert!(
            long(format!("\x1b[33m{head}\x1b[39m\r\n\x1b[33m{tail}\x1b[39m\r\n").as_bytes()),
            "wrapped"
        );
        assert!(
            long(format!("https://example.invalid/a\r\n\r\n  {head}  \r\n  {tail}\r\n").as_bytes()),
            "after a URL, indented"
        );
        assert!(long(&screen()));
        assert!(
            !long(format!("{head}\r\n\r\n{tail}\r\n").as_bytes()),
            "two short ones"
        );
        // A URL drawn to the terminal's edge goes on on the next line; the
        // line after a shorter one may be the token.
        let url = format!("open:https://example.invalid/{}", "a/".repeat(80));
        assert!(
            !long(format!("{}\r\n{token}\r\n", &url[..80]).as_bytes()),
            "a URL, wrapped"
        );
        assert!(
            !long(format!("{}\r\n{token}\r\n", &url[..160]).as_bytes()),
            "and by the terminal before"
        );
        assert!(
            !long(format!("\x1b[10C{}\r\n{token}\r\n", &url[..70]).as_bytes()),
            "and indented"
        );
        assert!(
            long(format!("{}\r\n{token}\r\n", &url[..79]).as_bytes()),
            "right after a URL"
        );
        assert!(
            long(format!("{}\r\n{head}\r\n{tail}\r\n", &url[..79]).as_bytes()),
            "right after a URL, wrapped"
        );
        assert!(
            !long(format!("{}\r\nPaste\r\n", "-".repeat(80)).as_bytes()),
            "a rule"
        );
        assert!(!long("_".repeat(200).as_bytes()), "another");
        for rule in [80, 200] {
            assert!(
                long(format!("{}\r\n{token}\r\n", "-".repeat(rule)).as_bytes()),
                "right under a rule"
            );
        }
        for edge in [" ".repeat(20), "\x1b[20C".into()] {
            assert!(
                long(format!("{}{edge}\r\n{token}\r\n", &url[..60]).as_bytes()),
                "after a URL and blank space to the edge"
            );
        }
        assert!(
            !long(
                format!("\x1b]8;;https://example.invalid/{token}\x07here\x1b]8;;\x07").as_bytes()
            ),
            "a link's address is not shown"
        );
        assert!(
            !long(
                "Browser\x1b[1Cdidnt\x1b[1Copen\x1b[1C"
                    .repeat(20)
                    .as_bytes()
            ),
            "words apart by cursor moves"
        );
    }

    #[test]
    fn lc03_a_pasted_token_is_its_lines_joined_up_to_an_empty_one() {
        let (head, tail) = TOKEN.split_at(46);
        let mut p = paste::Pasted::new();
        assert!(!p.add(b"\n  \r\n\n"), "empty lines first end nothing");
        assert!(!p.add(&[head, b"  \r\n ", tail].concat()));
        assert!(p.add(b"\n\nmore\n"));
        assert_eq!(&*p.all(), TOKEN);
        let mut p = paste::Pasted::new();
        assert!(!p.add(TOKEN));
        assert_eq!(&*p.all(), TOKEN, "a last line with no Enter");
        let mut p = paste::Pasted::new();
        assert!(p.add(&[b'a'; 10_000]));
        assert!(!sane(&p.all()), "far too long to be one");
    }

    /// A SIGTERM or SIGHUP that nobody took while the run was held is given
    /// at its end, not lost; a Ctrl-C was Claude Code's.
    #[cfg(unix)]
    #[test]
    fn lc03_a_signal_at_the_very_end_of_a_run_is_not_lost() {
        use super::imp::{Held, raise};
        for (sig, given) in [
            (libc::SIGTERM, Some(libc::SIGTERM)),
            (libc::SIGHUP, Some(libc::SIGHUP)),
            (libc::SIGINT, None),
        ] {
            let held = Held::install().unwrap();
            raise(sig);
            assert_eq!(held.end(), given);
        }
    }

    /// The paste path at a terminal: what is pasted is neither shown nor
    /// left to be read by what runs next, and a signal, while Claude Code
    /// runs or at the prompt, ends gruntas with the echo back.
    #[cfg(unix)]
    #[test]
    fn lc03_a_token_pasted_at_a_terminal_leaves_nothing_behind() {
        use super::terminal::Terminal;
        use std::os::unix::process::ExitStatusExt;
        const HOW: &str = "GRUNTAS_LC03_PASTE";
        if let Ok(claude) = std::env::var(HOW) {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.args(["-c", &claude]);
            let got = paste::run(cmd);
            let whole = got.as_ref().is_ok_and(|l| l.expose() == TOKEN);
            let mut left = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one pollfd, as the count says.
            let left = unsafe { libc::poll(&mut left, 1, 200) };
            println!("whole={whole} stopped={:?} left={left}.", got.err());
            std::process::exit(0);
        }
        let start = |claude: &str| {
            Terminal::run(Terminal::this_test(
                "claude::setup_token::tests::lc03_a_token_pasted_at_a_terminal_leaves_nothing_behind",
                &[(HOW, claude)],
            ))
        };
        let prompt = "What you paste is not shown.";
        let (head, tail) = TOKEN.split_at(46);

        let mut t = start("echo claude ran");
        t.wait_for(prompt);
        assert_eq!(t.echo_and_lines(), (false, true));
        t.type_keys(&[b"\n\n", head, b"\n", tail, b"\n\nspilled\nand more"].concat());
        assert!(t.ended().success());
        let shown = t.shown();
        assert!(
            shown.contains("whole=true stopped=None left=0."),
            "{shown:?}"
        );
        for piece in [head, tail, b"spilled"] {
            assert!(
                !shown.contains(&*String::from_utf8_lossy(piece)),
                "{shown:?}"
            );
        }
        assert_eq!(t.echo_and_lines(), (true, true));

        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            let mut t = start("echo claude ran");
            t.wait_for(prompt);
            t.type_keys(&[head, b"\n"].concat());
            t.signal(sig);
            assert_eq!(
                t.ended().signal(),
                Some(sig),
                "at the prompt: {:?}",
                t.shown()
            );
            assert_eq!(t.echo_and_lines(), (true, true));
        }

        // While Claude Code runs, which leaves the terminal raw.
        // It is ended too, far sooner than it would have, even one that
        // ignores it.
        for ignores in ["", "trap '' TERM HUP; "] {
            for sig in [libc::SIGTERM, libc::SIGHUP] {
                let mut t = start(&format!(
                    "{ignores}stty raw -echo; echo claude ran; exec sleep 30"
                ));
                t.wait_for("claude ran");
                t.signal(sig);
                assert_eq!(
                    t.ended().signal(),
                    Some(sig),
                    "{ignores:?}: {:?}",
                    t.shown()
                );
                assert_eq!(t.echo_and_lines(), (true, true));
                assert!(!t.shown().contains(prompt), "{:?}", t.shown());
                assert!(
                    t.shown().contains(super::imp::RESET),
                    "its screen's modes put back: {:?}",
                    t.shown()
                );
            }
        }

        // It is told by the same signal, and may end as it likes.
        let mut t =
            start("trap 'echo told; exit 0' TERM; echo claude ran; while :; do sleep 0.1; done");
        t.wait_for("claude ran");
        t.signal(libc::SIGTERM);
        assert_eq!(t.ended().signal(), Some(libc::SIGTERM), "{:?}", t.shown());
        assert!(
            t.shown().contains("told") && !t.shown().contains(prompt),
            "{:?}",
            t.shown()
        );
        assert!(
            !t.shown().contains(super::imp::RESET),
            "it put its own back: {:?}",
            t.shown()
        );

        // A Ctrl-C meant for Claude Code is its alone.
        let mut t = start("echo claude ran; sleep 1; kill -INT $$; sleep 5");
        t.wait_for("claude ran");
        t.signal(libc::SIGINT);
        assert!(t.ended().success());
        assert!(
            t.shown().contains("stopped=Some(Cancelled)"),
            "{:?}",
            t.shown()
        );
    }
}
