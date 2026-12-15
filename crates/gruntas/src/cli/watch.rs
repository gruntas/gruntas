//! `gruntas status --watch` (CLI language D9): the same screen as `gruntas
//! status`, drawn again every `REFRESH`, with one dim last line saying how
//! old it is. It reads no keys: Ctrl-C ends it, as it ends any command.
//! Off a terminal it refuses in one line.

use std::io::Write;
use std::time::{Duration, Instant};

/// How often the board is read and drawn again.
pub(crate) const REFRESH: Duration = Duration::from_secs(2);
/// The one line it says when it cannot run.
pub(crate) const REFUSAL: &str = "gruntas status --watch needs a terminal. gruntas status prints the board once.";

/// Why the watch can't run, in one line: not human output, or no terminal.
pub(crate) fn refusal(human: bool, tty: bool) -> Option<&'static str> {
    (!human || !tty).then_some(REFUSAL)
}

/// One read: the screen's lines, or why the board could not be read.
pub(crate) type Read = Result<Vec<String>, String>;

/// The dim last line: how long ago the screen was read.
pub(crate) fn footer(age: Duration, colour: bool) -> String {
    let secs = age.as_secs();
    crate::output::paint(colour, crate::output::DIM, &format!("Updated {secs}s ago · Ctrl-C to stop"))
}

/// A frame: the screen cleared, its lines, and the footer.
pub(crate) fn frame(lines: &[String], age: Duration, colour: bool) -> String {
    let mut out = String::from("\x1b[H\x1b[2J");
    for line in lines {
        out += line;
        out += "\r\n";
    }
    out += "\r\n";
    out += &footer(age, colour);
    out
}

/// Reads and draws until the process is stopped. A read that fails keeps
/// the last screen, its footer saying how old it is, and the reason under
/// it. `frames` caps how many it draws (the suite's); none in use.
pub(crate) fn run(out: &mut dyn Write, mut read: impl FnMut() -> Read, colour: bool, frames: Option<usize>) -> std::io::Result<()> {
    let mut shown: Vec<String> = Vec::new();
    let mut at = Instant::now();
    let mut drawn = 0;
    loop {
        match read() {
            Ok(lines) => {
                shown = lines;
                at = Instant::now();
            }
            Err(why) => {
                if shown.last().is_none_or(|l| *l != why) {
                    shown.push(why);
                }
            }
        }
        write!(out, "{}", frame(&shown, at.elapsed(), colour))?;
        out.flush()?;
        drawn += 1;
        if frames.is_some_and(|n| drawn >= n) {
            writeln!(out)?;
            return Ok(());
        }
        std::thread::sleep(REFRESH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_cli_9_off_a_terminal_it_refuses_in_one_line() {
        assert_eq!(refusal(true, false), Some(REFUSAL));
        assert_eq!(refusal(false, true), Some(REFUSAL));
        assert_eq!(refusal(true, true), None);
        assert_eq!(REFUSAL.lines().count(), 1);
    }

    /// R-CLI-9: two frames, each the screen and the dim footer, and no key
    /// read between them.
    #[test]
    fn r_cli_9_watch_draws_two_frames_and_reads_no_keys() {
        let mut out = Vec::new();
        let mut n = 0;
        run(
            &mut out,
            || {
                n += 1;
                Ok(vec![format!("{n} sessions · 1 machine")])
            },
            false,
            Some(2),
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("\x1b[H\x1b[2J").count(), 2, "{text:?}");
        assert!(text.contains("1 sessions · 1 machine") && text.contains("2 sessions · 1 machine"), "{text:?}");
        assert_eq!(text.matches("Updated 0s ago · Ctrl-C to stop").count(), 2, "{text:?}");
        // A failed read keeps the last screen and says why under it.
        let mut out = Vec::new();
        let mut first = true;
        run(
            &mut out,
            || {
                let r = if first { Ok(vec!["3 sessions".to_string()]) } else { Err("the board can't be read now".to_string()) };
                first = false;
                r
            },
            false,
            Some(2),
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let last = text.rsplit("\x1b[H\x1b[2J").next().unwrap();
        assert!(last.contains("3 sessions") && last.contains("the board can't be read now"), "{last:?}");
    }
}
