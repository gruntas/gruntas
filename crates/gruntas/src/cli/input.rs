//! The three inputs (CLI language D3, D4): text, yes/no, and pick one. The
//! keyboard is read here and nowhere else (the input lint holds that), on
//! inquire, restyled once: a `?` in column 0, the question, and the answer
//! on the same line once given. No hotkeys: every answer ends with Enter.
//! Esc cancels (exit 1) and Ctrl-C cancels (exit 130), and either prints
//! `✗ Cancelled, nothing changed`.
//!
//! Each input takes a [`Question`] and is answered, in order (D4): by the
//! flag that answers it, by that flag's environment variable, by the debug
//! build's test answers, by the person at a terminal, by its default where
//! that is safe, and otherwise fails `needs_answer` with the question as
//! data. A question about who can read the person's sessions
//! ([`Question::person_only`]) takes no flag, variable or default: it needs
//! a terminal, as `chain::need_person` has always held.
// The lean builds carry the module, and few of its callers.
#![cfg_attr(not(feature = "harness"), allow(dead_code))]

use super::Ctx;
use crate::output::errors;
use crate::output::problem::{AnsweredBy, Problem, Question};
use gruntas_api::{fail, Error};

/// What the select prompt's last line says.
const PICK_HELP: &str = "Type to filter · ↑↓ to move · Enter to pick";

/// Whether the debug build's test suite stands in for the person.
fn unattended(ctx: &Ctx) -> bool {
    cfg!(debug_assertions) && ctx.env("GRUNTAS_TEST_UNATTENDED_DEVICE_APPROVAL") == "1"
}

/// The debug build's stand-in answer to the next input, from
/// GRUNTAS_TEST_ANSWERS (`|`-separated, taken in order).
fn test_answer(ctx: &Ctx) -> Option<String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    if !unattended(ctx) {
        return None;
    }
    let all = ctx.env("GRUNTAS_TEST_ANSWERS");
    let i = NEXT.fetch_add(1, Ordering::SeqCst);
    Some(all.split('|').nth(i).unwrap_or("").to_string())
}

/// Whether a person is at a terminal to be asked: stdin and stderr are
/// both one, and this is not CI.
pub(crate) fn terminal(ctx: &Ctx) -> bool {
    ctx.io.stdin_tty && ctx.io.err_tty && !super::in_ci(ctx)
}

/// The command as it was run, which a `needs_answer` fix repeats with the
/// flag: `gruntas run claude`.
fn command_line() -> String {
    let words: Vec<String> = std::env::args().skip(1).map(|w| if w.contains(' ') { format!("\"{w}\"") } else { w }).collect();
    format!("gruntas {}", words.join(" ")).trim().to_string()
}

/// Where an answer comes from before anyone is asked: `Some` when it is
/// answered already, `None` when the person at the terminal is to be asked.
fn answered(ctx: &Ctx, q: &Question, given: Option<String>) -> Result<Option<String>, Error> {
    if q.answered_by == AnsweredBy::Person {
        if let Some(a) = test_answer(ctx) {
            return Ok(Some(a));
        }
        // A person at a terminal; or, where `chain::need_person` let them
        // through with the kit's words piped in, the questions asked at the
        // terminal itself, which inquire reads (/dev/tty).
        let piped_words = ctx.io.err_tty && PIPED_WORDS.load(std::sync::atomic::Ordering::SeqCst);
        if !(ctx.io.stdin_tty && ctx.io.err_tty || piped_words) {
            return Err(fail("confirmation_required", format!("{} needs a person at a terminal, so run it in one", q.message.trim_end_matches('?'))));
        }
        return Ok(None);
    }
    if let Some(g) = given {
        return Ok(Some(g));
    }
    if let Some(v) = q.env.as_deref().map(|var| ctx.env(var)).filter(|v| !v.is_empty()) {
        return Ok(Some(v));
    }
    if let Some(a) = test_answer(ctx) {
        return Ok(Some(a));
    }
    if terminal(ctx) {
        return Ok(None);
    }
    match &q.default {
        Some(d) if q.safe_to_default => Ok(Some(d.clone())),
        _ => Err(Problem::needs_answer(q.clone(), &command_line()).into()),
    }
}

/// inquire, styled as the language is, once: `?` in blue where there is
/// colour, `>` for the highlighted choice, nothing when cancelled (the
/// error says so).
fn style(colour: bool) {
    use inquire::ui::{Color, RenderConfig, StyleSheet, Styled};
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let mut c = RenderConfig::empty();
        let blue = |s: &'static str| if colour { Styled::new(s).with_fg(Color::LightBlue) } else { Styled::new(s) };
        c.prompt_prefix = blue("?");
        c.answered_prompt_prefix = blue("?");
        c.highlighted_option_prefix = Styled::new(">");
        c.unhighlighted_option_prefix = Styled::new(" ");
        c.canceled_prompt_indicator = Styled::new("");
        if colour {
            c.help_message = StyleSheet::new().with_attr(inquire::ui::Attributes::empty()).with_fg(Color::DarkGrey);
            c.error_message = inquire::ui::ErrorMessageRenderConfig::empty().with_prefix(Styled::new("✗").with_fg(Color::LightRed));
        } else {
            c.error_message = inquire::ui::ErrorMessageRenderConfig::empty().with_prefix(Styled::new("✗"));
        }
        inquire::set_global_render_config(c);
    });
}

/// How an input the person left ends: Esc is a cancel (exit 1), Ctrl-C an
/// interrupt (exit 130). Either way nothing changed.
fn left(e: inquire::InquireError) -> Error {
    match e {
        inquire::InquireError::OperationInterrupted => Problem::new("input_interrupted", "Cancelled, nothing changed").into(),
        inquire::InquireError::OperationCanceled => errors::cancelled(),
        other => fail("input_failed", format!("the terminal could not be read: {other}")),
    }
}

/// What was typed before a question was asked is not its answer: an Enter
/// pressed while waiting would otherwise take it. Discarded from crossterm's
/// own queue, which inquire reads and which may hold keys read ahead, and
/// from the terminal's.
fn discard_typed_ahead() -> Result<(), Error> {
    use std::io::IsTerminal as _;
    // The terminal inquire reads: stdin, or /dev/tty when the kit's words
    // were piped in (crossterm opens it then).
    let piped = PIPED_WORDS.load(std::sync::atomic::Ordering::SeqCst);
    if !std::io::stdin().is_terminal() && !piped {
        return Ok(());
    }
    // The terminal's own queue first, so crossterm finds nothing half
    // typed to wait on; then the keys crossterm already read and parsed.
    flush_terminal();
    let mut interrupted = false;
    if crossterm::terminal::enable_raw_mode().is_ok() {
        while crossterm::event::poll(std::time::Duration::ZERO).unwrap_or(false) {
            if let Ok(crossterm::event::Event::Key(k)) = crossterm::event::read() {
                interrupted |= k.code == crossterm::event::KeyCode::Char('c') && k.modifiers.contains(crossterm::event::KeyModifiers::CONTROL);
            }
        }
        let _ = crossterm::terminal::disable_raw_mode();
    }
    flush_terminal();
    if interrupted {
        return Err(Problem::new("input_interrupted", "Cancelled, nothing changed").into());
    }
    Ok(())
}

/// Discards what the terminal holds unread: on stdin when it is the
/// terminal, else on /dev/tty.
fn flush_terminal() {
    #[cfg(unix)]
    {
        use std::io::IsTerminal as _;
        use std::os::fd::AsRawFd as _;
        let tty = (!std::io::stdin().is_terminal()).then(|| std::fs::File::open("/dev/tty").ok()).flatten();
        let fd = tty.as_ref().map_or(0, |f| f.as_raw_fd());
        // SAFETY: tcflush only discards pending input on a terminal fd this
        // process holds open.
        unsafe {
            libc::tcflush(fd, libc::TCIFLUSH);
        }
    }
}

/// Set by `chain::need_person` when it lets a person through with the
/// kit's words piped in: the questions that follow are asked at the
/// terminal itself.
pub(crate) static PIPED_WORDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Text (D3): `? Name this machine [elvinas-mbp]:`, Enter alone takes the
/// default. A secret question is not echoed. `given` is the flag's value.
pub(crate) fn text(ctx: &mut Ctx, q: &Question, given: Option<String>) -> Result<String, Error> {
    super::journey::record(super::journey::Event::Question(&q.message));
    if let Some(a) = answered(ctx, q, given)? {
        return Ok(if a.is_empty() { q.default.clone().unwrap_or_default() } else { a });
    }
    ask_text(colour(ctx), q)
}

/// The text prompt itself, at a terminal.
fn ask_text(colour: bool, q: &Question) -> Result<String, Error> {
    style(colour);
    discard_typed_ahead()?;
    let message = match &q.default {
        Some(d) if !q.secret => format!("{} [{d}]:", q.message.trim_end_matches(':')),
        _ => format!("{}:", q.message.trim_end_matches(':')),
    };
    let typed = if q.secret {
        inquire::Password::new(&message).without_confirmation().with_display_mode(inquire::PasswordDisplayMode::Hidden).prompt()
    } else {
        inquire::Text::new(&message).prompt()
    }
    .map_err(left)?;
    Ok(if typed.trim().is_empty() { q.default.clone().unwrap_or_default() } else { typed })
}

/// A yes/no only the person answers (D4's exception: it changes who can
/// read their sessions or answers in their name), no by default: what
/// follows `chain::need_person`.
pub(crate) fn person_yes(ctx: &mut Ctx, id: &str, message: &str) -> Result<bool, Error> {
    confirm(ctx, &Question::yes_no(id, message.trim_end_matches(" [y/N]")).default("n").person_only(), None)
}

/// Read as a yes or a no: `y`, `yes`, `n`, `no`, any case. Typed at the
/// keyboard, or for a question only a person answers, nothing else is.
fn typed_yes_no(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

/// As `typed_yes_no`, and the values a variable or a flag may carry:
/// `true`, `1`, `false`, `0`.
fn yes_no(s: &str) -> Option<bool> {
    typed_yes_no(s).or_else(|| match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    })
}

/// Yes/no (D3): `? Start the gruntas server here? [y/N]`. With a default
/// (`y` or `n`), Enter alone takes it; with none (a destructive question),
/// Enter alone asks again. Typed-ahead input is discarded first.
pub(crate) fn confirm(ctx: &mut Ctx, q: &Question, given: Option<bool>) -> Result<bool, Error> {
    super::journey::record(super::journey::Event::Question(&q.message));
    let default = q.default.as_deref().and_then(yes_no);
    if let Some(a) = answered(ctx, q, given.map(|b| if b { "y".into() } else { "n".into() }))? {
        let read = if q.answered_by == AnsweredBy::Person { typed_yes_no(&a) } else { yes_no(&a) };
        return match (read, default) {
            (Some(b), _) => Ok(b),
            (None, Some(d)) if a.trim().is_empty() => Ok(d),
            _ => Err(fail("bad_answer", format!("{a:?} is not a yes or a no"))),
        };
    }
    ask_yes_no(colour(ctx), &q.message, default)
}

/// The yes/no prompt itself, at a terminal.
fn ask_yes_no(colour: bool, message: &str, default: Option<bool>) -> Result<bool, Error> {
    style(colour);
    discard_typed_ahead()?;
    let hint = match default {
        Some(true) => "[Y/n]",
        Some(false) => "[y/N]",
        None => "[y/n]",
    };
    let validator = move |s: &str| -> Result<inquire::validator::Validation, inquire::CustomUserError> {
        use inquire::validator::Validation;
        Ok(match (typed_yes_no(s), default, s.trim().is_empty()) {
            (Some(_), ..) | (None, Some(_), true) => Validation::Valid,
            (None, None, true) => Validation::Invalid("No default: type y or n".into()),
            _ => Validation::Invalid("Type y or n".into()),
        })
    };
    let asked = format!("{message} {hint}");
    let typed = inquire::Text::new(&asked).with_validator(validator).with_formatter(&|s| match typed_yes_no(s) {
        Some(true) => "yes".into(),
        Some(false) => "no".into(),
        None => String::new(),
    });
    let typed = typed.prompt().map_err(left)?;
    Ok(typed_yes_no(&typed).or(default).unwrap_or(false))
}

/// Pick one (D3): arrows move, typing filters, Enter picks; a single
/// choice is never asked. The answer is the choice's index in
/// `q.choices`. `given` names a choice, as its flag would.
pub(crate) fn select(ctx: &mut Ctx, q: &Question, given: Option<String>) -> Result<usize, Error> {
    if q.choices.len() == 1 {
        return Ok(0);
    }
    if q.choices.is_empty() {
        return Err(fail("nothing_to_pick", format!("{} There is nothing to pick from.", q.message)));
    }
    super::journey::record(super::journey::Event::Question(&q.message));
    if let Some(a) = answered(ctx, q, given)? {
        let a = a.trim();
        let by_number = a.parse::<usize>().ok().filter(|n| (1..=q.choices.len()).contains(n)).map(|n| n - 1);
        let named = q.choices.iter().position(|c| c == a || c.split_whitespace().next() == Some(a));
        return by_number.or(named).ok_or_else(|| fail("bad_answer", format!("{a:?} is not one of: {}", q.choices.join(", "))));
    }
    ask_select(colour(ctx), q)
}

/// The pick-one prompt itself, at a terminal.
fn ask_select(colour: bool, q: &Question) -> Result<usize, Error> {
    style(colour);
    discard_typed_ahead()?;
    let start = q.default.as_ref().and_then(|d| q.choices.iter().position(|c| c == d)).unwrap_or(0);
    let picked = inquire::Select::new(&q.message, q.choices.clone()).with_help_message(PICK_HELP).with_starting_cursor(start).raw_prompt().map_err(left)?;
    Ok(picked.index)
}

/// Whether stderr, where inputs are drawn, gets colour.
fn colour(ctx: &Ctx) -> bool {
    crate::output::colour_for(ctx.io.err_tty, ctx.io.env)
}

/// Whether stderr gets colour, for a caller with no `Ctx`.
fn colour_here() -> bool {
    use std::io::IsTerminal as _;
    crate::output::colour_for(std::io::stderr().is_terminal(), &|k| std::env::var(k).unwrap_or_default())
}

/// The inputs for a caller that has already made sure a person is at the
/// terminal and has no `Ctx` to hand: the same prompts, asked at once.
pub(crate) mod here {
    use super::*;

    /// A yes/no; Esc and Ctrl-C cancel.
    pub(crate) fn yes_no(message: &str, default: Option<bool>) -> Result<bool, Error> {
        super::super::journey::record(super::super::journey::Event::Question(message));
        ask_yes_no(colour_here(), message, default)
    }

    /// Text, or a secret one; Enter alone takes the default.
    pub(crate) fn text(q: &Question) -> Result<String, Error> {
        super::super::journey::record(super::super::journey::Event::Question(&q.message));
        ask_text(colour_here(), q)
    }

    /// Pick one, by index; a single choice is never asked.
    pub(crate) fn select(q: &Question) -> Result<usize, Error> {
        if q.choices.len() == 1 {
            return Ok(0);
        }
        super::super::journey::record(super::super::journey::Event::Question(&q.message));
        ask_select(colour_here(), q)
    }
}

/// One line piped on stdin, at most `max` bytes, never reallocated (so no
/// copy of a secret is left behind): the one way input that is not typed
/// at a prompt is read (`--code-stdin`, the kit's words, a pasted address).
#[cfg(feature = "harness")]
pub(crate) fn piped(max: usize, whole: bool) -> Result<gruntas_client::Zeroizing<String>, Error> {
    use std::io::{BufRead as _, Read as _};
    let mut raw = gruntas_client::Zeroizing::new(String::with_capacity(max + 1));
    let read = if whole { std::io::stdin().take(max as u64 + 1).read_to_string(&mut raw) } else { std::io::stdin().lock().take(max as u64).read_line(&mut raw) };
    read.map_err(|e| fail("stdin_unreadable", format!("stdin could not be read: {e}")))?;
    Ok(raw)
}

/// One answer from a set of keys, in plain text on stderr: onboarding's
/// last hotkey prompts until its own list moves them to the three inputs
/// (R-CLI-14), and then deleted. When every key is a single character (or
/// Enter), the answer is the key pressed: `""` for Enter alone. Otherwise
/// it is a line, trimmed and lower-cased. `"esc"` at the end of input.
pub(crate) fn legacy_key(ctx: &mut Ctx, title: &str, options: &[(&str, &str)]) -> String {
    use std::io::BufRead as _;
    super::journey::record(super::journey::Event::Question(title));
    if let Some(a) = test_answer(ctx) {
        return a;
    }
    if discard_typed_ahead().is_err() {
        return "esc".into();
    }
    let keys: Vec<String> = options.iter().map(|(k, what)| format!("[{k}] {what}")).collect();
    let _ = if keys.is_empty() { write!(ctx.io.stderr, "\n{title} ") } else { write!(ctx.io.stderr, "\n{title}\n  {} ", keys.join("   ")) };
    let _ = ctx.io.stderr.flush();
    #[cfg(unix)]
    let one_key = (ctx.io.stdin_tty && !options.is_empty() && options.iter().all(|(k, _)| k.len() == 1 || *k == "Enter")).then(read_one_key).flatten();
    #[cfg(unix)]
    if let Some(answer) = one_key {
        let _ = writeln!(ctx.io.stderr);
        return answer;
    }
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) {
        Ok(0) | Err(_) => "esc".into(),
        Ok(_) => line.trim().to_ascii_lowercase(),
    }
}

/// One key from the terminal, read without Enter: echo and line editing are
/// off for the read and restored after it. Enter is `""`, Esc (or any escape
/// sequence) is `"esc"`, and Ctrl-C stops the process as it always does, once
/// the terminal is back to how it was. `None` when stdin is not a terminal
/// gruntas can change, so the caller reads a line instead.
#[cfg(unix)]
fn read_one_key() -> Option<String> {
    // SAFETY: termios is plain data, and every call below is on fd 0 with
    // the struct it reads or writes.
    unsafe {
        let mut orig: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut orig) != 0 {
            return None;
        }
        let mut raw = orig;
        // ISIG is off so Ctrl-C arrives as a byte: the terminal is restored
        // before the signal is raised again, below.
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        if libc::tcsetattr(0, libc::TCSANOW, &raw) != 0 {
            return None;
        }
        let mut byte = [0u8; 1];
        let n = libc::read(0, byte.as_mut_ptr().cast(), 1);
        libc::tcsetattr(0, libc::TCSANOW, &orig);
        Some(match (n, byte[0]) {
            (n, _) if n <= 0 => "esc".into(),
            (_, b'\n' | b'\r') => String::new(),
            (_, 0x03) => {
                libc::raise(libc::SIGINT);
                "esc".into()
            }
            (_, 0x1b) => "esc".into(),
            (_, b) => (b as char).to_ascii_lowercase().to_string(),
        })
    }
}

/// `gruntas __input <text|secret|yes|no|destructive|pick|person> [given]`,
/// in the debug build only: one input asked as a command would ask it, and
/// the answer printed, so the suite can drive each input at a
/// pseudo-terminal and with none (tests/cli_inputs.rs). `given` stands for
/// the value of the flag that answers it. Not in a release build.
#[cfg(debug_assertions)]
pub(crate) fn try_one(ctx: &mut Ctx, kind: &str, given: Option<String>) -> Result<(), Error> {
    let flag = given.as_deref().map(|g| g == "yes");
    // Time for the suite to type ahead of the question, for certain.
    if let Ok(ms) = ctx.env("GRUNTAS_TEST_INPUT_DELAY_MS").parse::<u64>() {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    let answer = match kind {
        "text" => text(ctx, &Question::text("name", "Name this machine").default("elvinas-mbp").flag("--name").env("GRUNTAS_TEST_NAME"), given)?,
        "secret" => text(ctx, &Question::text("token", "Token").secret().flag("--token"), given)?,
        "yes" => confirm(ctx, &Question::yes_no("start", "Start the gruntas server here?").safe_default("n").flag("--yes"), flag)?.to_string(),
        "no" => confirm(ctx, &Question::yes_no("start", "Start the gruntas server here?").default("n").flag("--yes"), flag)?.to_string(),
        "destructive" => confirm(ctx, &Question::yes_no("remove", "Remove elvinas-mbp and rotate your key?").flag("--yes"), flag)?.to_string(),
        "pick" => {
            let q = Question::select("account", "Which account should this run on?", ["claude:herder", "claude:herder-2", "claude:trip1"]).default("claude:herder").flag("--account");
            q.choices[select(ctx, &q, given)?].clone()
        }
        "person" => confirm(ctx, &Question::yes_no("kit", "Saved the 12 words?").default("n").person_only(), flag)?.to_string(),
        _ => return Err(fail("bad_argument", "text, secret, yes, no, destructive, pick or person")),
    };
    let _ = writeln!(ctx.io.stdout, "answer: {answer}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_cli_3_yes_and_no_are_read_in_any_case() {
        for (s, b) in [("y", Some(true)), ("YES", Some(true)), (" n ", Some(false)), ("No", Some(false)), ("", None), ("maybe", None)] {
            assert_eq!(yes_no(s), b, "{s:?}");
            assert_eq!(typed_yes_no(s), b, "{s:?}");
        }
        // A variable may say 1 or true; a person types y or yes.
        assert_eq!((yes_no("1"), yes_no("true")), (Some(true), Some(true)));
        assert_eq!((typed_yes_no("1"), typed_yes_no("true")), (None, None));
    }
}
