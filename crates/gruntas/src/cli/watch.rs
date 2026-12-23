//! `gruntas status --watch` (CLI language D9): the same screen as `gruntas
//! status`, read again every `REFRESH`, drawn to fit the terminal, with one
//! dim last line saying how old it is. It reads no keys: Ctrl-C ends it, as
//! it ends any command. Off a terminal it refuses in one line.

use std::io::Write;
use std::time::{Duration, Instant};

/// How often the board is read again.
pub(crate) const REFRESH: Duration = Duration::from_secs(2);
/// The one line it says when it cannot run.
pub(crate) const REFUSAL: &str =
    "gruntas status --watch needs a terminal. gruntas status prints the board once.";

/// Why the watch can't run, in one line: not human output, or no terminal.
pub(crate) fn refusal(human: bool, tty: bool) -> Option<&'static str> {
    (!human || !tty).then_some(REFUSAL)
}

/// One read: the screen's lines, or why the board could not be read.
pub(crate) type Read = Result<Vec<String>, String>;

/// The dim last line: how long ago the screen was read.
pub(crate) fn footer(age: Duration, colour: bool) -> String {
    let secs = age.as_secs();
    crate::output::paint(
        colour,
        crate::output::DIM,
        &format!("Updated {secs}s ago · Ctrl-C to stop"),
    )
}

/// A frame of at most `rows` lines: the screen cleared, its lines (the
/// first kept, the rest cut to fit with `+ N more`), what failed last
/// read, and the footer, each line ended.
pub(crate) fn frame(
    lines: &[String],
    failed: Option<&str>,
    age: Duration,
    (cols, rows): (usize, usize),
    colour: bool,
) -> String {
    let cols = cols.max(20);
    // The terminal's rows a line takes: a narrow one wraps it.
    let height = |l: &String| crate::output::ui::visible(l).div_ceil(cols).max(1);
    let below: Vec<String> = failed
        .map(|f| {
            crate::output::ui::wrap(
                &gruntas_client::board::sanitise(f, 400),
                72.min(cols),
                "! ",
                "  ",
            )
        })
        .unwrap_or_default();
    // Lines, a blank, the footer, and the row the cursor ends on: never a
    // scroll, so line 1 stays.
    let room = rows
        .saturating_sub(3 + below.iter().map(height).sum::<usize>())
        .max(1);
    let mut shown: Vec<String> = Vec::new();
    let mut used = 0;
    for (i, l) in lines.iter().enumerate() {
        let rest = lines.len() - i;
        // Room kept for the `+ N more` line, unless this is the last.
        if used + height(l) + usize::from(rest > 1) > room {
            shown.push(format!("  + {rest} more lines: gruntas status --detail"));
            break;
        }
        used += height(l);
        shown.push(l.clone());
    }
    let mut out = String::from("\x1b[H\x1b[2J");
    for line in shown.iter().chain(&below) {
        out += line;
        out += "\r\n";
    }
    out += "\r\n";
    out += &footer(age, colour);
    out += "\r\n";
    out
}

/// Reads every `REFRESH` and draws until the process is stopped, the
/// footer's age redrawn each second between reads. A read that fails keeps
/// the last screen, says why under it, and its age grows. `size` gives the
/// terminal's rows; `frames` caps how many reads it draws (the suite's).
pub(crate) fn run(
    out: &mut dyn Write,
    mut read: impl FnMut() -> Read,
    size: impl Fn() -> (usize, usize),
    colour: bool,
    frames: Option<usize>,
) -> std::io::Result<()> {
    let mut shown: Vec<String> = Vec::new();
    let mut failed: Option<String>;
    let mut at = Instant::now();
    let mut drawn = 0;
    loop {
        match read() {
            Ok(lines) => {
                shown = lines;
                failed = None;
                at = Instant::now();
            }
            Err(why) => failed = Some(why),
        }
        drawn += 1;
        if frames.is_some_and(|n| drawn >= n) {
            write!(
                out,
                "{}",
                frame(&shown, failed.as_deref(), at.elapsed(), size(), colour)
            )?;
            return out.flush();
        }
        let next = Instant::now() + REFRESH;
        while Instant::now() < next {
            write!(
                out,
                "{}",
                frame(&shown, failed.as_deref(), at.elapsed(), size(), colour)
            )?;
            out.flush()?;
            std::thread::sleep(
                Duration::from_secs(1).min(next.saturating_duration_since(Instant::now())),
            );
        }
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

    /// A failed read keeps the last screen, says why under it, and a read
    /// that works again takes it away.
    #[test]
    fn r_cli_9_a_failed_read_keeps_the_screen() {
        let mut out = Vec::new();
        let mut reads = vec![
            Ok(vec!["4 sessions".to_string()]),
            Err("the board can't be read now".to_string()),
            Ok(vec!["3 sessions".to_string()]),
        ]
        .into_iter();
        run(
            &mut out,
            || reads.next().unwrap(),
            || (100, 40),
            false,
            Some(3),
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let frames: Vec<&str> = text
            .split("\x1b[H\x1b[2J")
            .filter(|f| !f.is_empty())
            .collect();
        assert!(
            frames.iter().any(|f| f.contains("4 sessions")
                && f.contains("can't be read")
                && f.contains("Updated 2s ago")),
            "the last screen kept, its age growing: {frames:?}"
        );
        let last = frames.last().unwrap();
        assert!(
            last.contains("3 sessions") && !last.contains("can't be read"),
            "{last:?}"
        );
    }

    /// R-CLI-9: frames of the screen and the dim footer, and no key read
    /// between them; the last ends its line.
    #[test]
    fn r_cli_9_watch_draws_frames_and_reads_no_keys() {
        let mut out = Vec::new();
        let mut n = 0;
        run(
            &mut out,
            || {
                n += 1;
                Ok(vec![format!("{n} sessions · 1 machine")])
            },
            || (100, 40),
            false,
            Some(1),
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.starts_with("\x1b[H\x1b[2J1 sessions · 1 machine\r\n")
                && text.ends_with("Updated 0s ago · Ctrl-C to stop\r\n"),
            "{text:?}"
        );
    }

    #[test]
    fn r_cli_9_a_frame_fits_the_terminal_and_says_a_failed_read_once() {
        let lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        let f = frame(
            &lines,
            Some("the board can't be read now"),
            Duration::from_secs(7),
            (100, 10),
            false,
        );
        let rows: Vec<&str> = f
            .trim_start_matches("\x1b[H\x1b[2J")
            .split("\r\n")
            .collect();
        assert!(f.matches("\r\n").count() < 10, "no scroll: {rows:?}");
        assert_eq!(rows[0], "line 0", "the header stays");
        assert!(
            rows.iter()
                .any(|r| r.starts_with("  + ") && r.ends_with("gruntas status --detail")),
            "{rows:?}"
        );
        assert_eq!(
            rows.iter().filter(|r| r.contains("can't be read")).count(),
            1
        );
        assert!(f.contains("Updated 7s ago"));
        // A narrow terminal wraps long lines: still no scroll.
        let long: Vec<String> = (0..30)
            .map(|i| format!("line {i} {}", "x".repeat(60)))
            .collect();
        let f = frame(&long, None, Duration::ZERO, (50, 12), false);
        let rows: usize = f
            .trim_start_matches("\x1b[H\x1b[2J")
            .split("\r\n")
            .map(|l| l.chars().count().div_ceil(50).max(1))
            .sum();
        // The rows written, and the one the cursor rests on.
        assert!(rows <= 12, "{rows} rows on a 12-row terminal: {f:?}");
    }
}
