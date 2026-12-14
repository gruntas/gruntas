//! `gruntas status --watch` (W1 D12, D13, R-BRD-8): the board, live and
//! read-only. It is read again at least every `REFRESH`; ↑↓ move between
//! rows, Enter opens a row's details, Esc closes them, `q` quits. Drawn with
//! ratatui on the crossterm gruntas already links. Off a terminal, under
//! `MIN_SIZE`, or with `--json`, it refuses in one line; leaving it always
//! restores the terminal, after a panic too (`Restore`).

use gruntas_client::board::{attach_command, sanitise, Group, Row, View};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::time::{Duration, Instant};

/// The least terminal the live board takes (columns, rows).
pub(crate) const MIN_SIZE: (u16, u16) = (80, 20);
/// How often the board is read again.
pub(crate) const REFRESH: Duration = Duration::from_secs(2);
/// The one line it says when it cannot run.
pub(crate) const REFUSAL: &str = "gruntas status --watch needs a terminal at least 80×20; gruntas status prints the board once.";
pub(crate) const FOOTER: &str = "↑↓ move · Enter details · q quit";

/// Why the live board can't run, in one line (R-BRD-8): not human output,
/// no terminal on stdout or stdin, or one smaller than `MIN_SIZE`.
pub(crate) fn refusal(human: bool, tty: bool, stdin_tty: bool, (cols, rows): (u16, u16)) -> Option<&'static str> {
    (!human || !tty || !stdin_tty || cols < MIN_SIZE.0 || rows < MIN_SIZE.1).then_some(REFUSAL)
}

/// What one read gives the live board: its header lines, the board, and
/// what an empty board says; or why it could not be read.
pub(crate) type Read = Result<(Vec<String>, View, String), String>;

/// One line of the live board: a group's heading, a row, or how many
/// more a project has.
enum Item<'a> {
    Heading(String),
    Row(&'a Row),
}

/// The live board's state: the board as last read, which row is chosen,
/// and whether its details are open.
pub(crate) struct Watch {
    pub(crate) header: Vec<String>,
    pub(crate) view: View,
    /// What an empty board says.
    pub(crate) empty: String,
    /// The chosen row, by session id, so a read that reorders the board
    /// keeps the choice on the same row.
    chosen: Option<String>,
    open: bool,
}

impl Watch {
    pub(crate) fn new(header: Vec<String>, view: View, empty: String) -> Watch {
        let mut w = Watch { header, view, empty, chosen: None, open: false };
        w.chosen = w.rows().first().map(|r| r.session_id.clone());
        w
    }

    /// Every row the live board lists: each group's, Quiet only counted.
    fn rows(&self) -> Vec<&Row> {
        self.view.groups.iter().filter(|g| g.group != Group::Quiet).flat_map(|g| g.rows.iter()).collect()
    }

    fn items(&self) -> Vec<Item<'_>> {
        let mut items = Vec::new();
        for g in self.view.groups.iter().filter(|g| g.count > 0) {
            let words = if g.group == Group::Quiet { format!("{} {} this week", g.group.heading(), g.count) } else { format!("{} {}", g.group.heading(), g.count) };
            items.push(Item::Heading(words));
            if g.group != Group::Quiet {
                items.extend(g.rows.iter().map(Item::Row));
            }
        }
        items
    }

    /// The board read again: the choice kept on its row while it is there.
    pub(crate) fn set_view(&mut self, view: View) {
        self.view = view;
        let rows = self.rows();
        if !self.chosen.as_ref().is_some_and(|c| rows.iter().any(|r| r.session_id == *c)) {
            self.chosen = rows.first().map(|r| r.session_id.clone());
            self.open = false;
        }
    }

    fn chosen_index(&self) -> Option<usize> {
        let rows = self.rows();
        self.chosen.as_ref().and_then(|c| rows.iter().position(|r| r.session_id == *c))
    }

    /// A read taken: the board and its header, or, when it could not be
    /// read, the last board kept and the header saying why.
    pub(crate) fn take(&mut self, read: Read) {
        match read {
            Ok((header, view, empty)) => {
                self.header = header;
                self.empty = empty;
                self.set_view(view);
            }
            Err(why) => {
                self.header.truncate(1);
                self.header.push(why);
            }
        }
    }

    /// A key pressed: whether to quit. Ctrl-C quits as `q` does: raw mode
    /// takes the signal away.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return true;
        }
        let rows: Vec<String> = self.rows().iter().map(|r| r.session_id.clone()).collect();
        let at = self.chosen_index();
        match key.code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc => self.open = false,
            KeyCode::Enter if at.is_some() => self.open = true,
            KeyCode::Up if !self.open => self.chosen = at.and_then(|i| rows.get(i.saturating_sub(1))).or(rows.first()).cloned(),
            KeyCode::Down if !self.open => self.chosen = at.map_or(rows.first(), |i| rows.get((i + 1).min(rows.len().saturating_sub(1)))).cloned(),
            _ => {}
        }
        false
    }

    /// The board drawn on `f`: its header, its groups and rows, the chosen
    /// one marked, its details over it when open, and the keys.
    pub(crate) fn draw(&self, f: &mut Frame) {
        let head = u16::try_from(self.header.len().clamp(1, 3) + 1).unwrap_or(2);
        let [top, body, bottom] = Layout::vertical([Constraint::Length(head), Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        // Each line sanitised on its own: a line break is no part of one.
        let header: Vec<Line> = self.header.iter().take(3).map(|l| Line::from(sanitise(l, top.width as usize))).collect();
        f.render_widget(Paragraph::new(header), top);
        let items = self.items();
        let mut selected = None;
        let lines: Vec<ListItem> = items
            .iter()
            .enumerate()
            .map(|(i, item)| match item {
                Item::Heading(h) => ListItem::new(Line::from(h.clone())).style(Style::default().add_modifier(Modifier::BOLD)),
                Item::Row(r) => {
                    if self.chosen.as_deref() == Some(r.session_id.as_str()) {
                        selected = Some(i);
                    }
                    ListItem::new(Line::from(super::board::row_line(r)))
                }
            })
            .collect();
        if lines.is_empty() {
            f.render_widget(Paragraph::new(sanitise(&self.empty, body.width as usize)), body);
        } else {
            let mut state = ListState::default().with_selected(selected);
            f.render_stateful_widget(List::new(lines).highlight_style(Style::default().add_modifier(Modifier::REVERSED)), body, &mut state);
        }
        f.render_widget(Paragraph::new(FOOTER), bottom);
        if self.open
            && let Some(r) = self.rows().into_iter().find(|r| Some(&r.session_id) == self.chosen.as_ref())
        {
            let area = body.inner(ratatui::layout::Margin { horizontal: 2, vertical: 1 });
            f.render_widget(Clear, area);
            let text: Vec<Line> = details(r, area.width.saturating_sub(2) as usize).into_iter().map(Line::from).collect();
            f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }).block(Block::default().borders(Borders::ALL).title(" details · Esc closes ")), area);
        }
    }
}

/// A row's details (D13): its title and reason, summary, branch, worktree,
/// machine, session id, children, and the command that attaches to it when
/// its id has the strict shape (D14). Every string sanitised to `width`.
pub(crate) fn details(r: &Row, width: usize) -> Vec<String> {
    let field = |k: &str, v: Option<&str>| format!("{k:<10}{}", sanitise(v.unwrap_or("-"), width.saturating_sub(10)));
    let mut lines = vec![sanitise(&format!("\"{}\"", r.title), width), sanitise(&r.reason, width), String::new()];
    lines.push(field("summary", r.summary.as_deref()));
    lines.push(field("project", r.project.as_deref()));
    lines.push(field("branch", r.branch.as_deref()));
    lines.push(field("worktree", r.worktree.as_deref()));
    lines.push(field("machine", Some(&r.machine_name)));
    lines.push(field("harness", r.harness.as_deref()));
    lines.push(field("session", Some(&r.session_id)));
    for c in &r.children {
        lines.push(field("child", Some(&format!("{} · {}", c.session_id, c.reason))));
    }
    lines.push(match attach_command(&r.session_id).filter(|_| r.steerable) {
        Some(cmd) => field("attach", Some(&cmd)),
        None if r.discovered => field("attach", Some("restart it to steer")),
        None => field("attach", None),
    });
    lines
}

/// Calls its function as it is dropped, unwinding from a panic included:
/// the terminal put back however the live board ends.
pub(crate) struct Restore<F: FnMut()>(pub(crate) F);

impl<F: FnMut()> Drop for Restore<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Calls `restore` from the panic hook, before the panic's message is
/// printed, then the hook that was there: a panic anywhere, unwinding or
/// aborting, leaves the terminal as it found it.
pub(crate) fn restore_on_panic(restore: fn()) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        before(info);
    }));
}

/// Runs the live board until `q` or Ctrl-C: `read` gives the board,
/// called at the start and every `REFRESH`, timed from the start of the
/// read before.
pub(crate) fn run(mut read: impl FnMut() -> Read) -> std::io::Result<()> {
    let mut w = Watch::new(vec![String::new()], gruntas_client::board::sort(&[], gruntas_client::board::Scope { project: None, this_machine_only: true }, jiff::Timestamp::now()), String::new());
    let mut read_at = Instant::now();
    w.take(read());
    // Raw mode and the alternate screen; put back on every way out: the
    // guard as it unwinds or returns, and on a panic in a build that aborts
    // our own hook, tested, beside the one `init` installs: putting the
    // terminal back twice does no harm.
    let mut terminal = ratatui::init();
    restore_on_panic(ratatui::restore);
    let _restore = Restore(ratatui::restore);
    loop {
        terminal.draw(|f| w.draw(f))?;
        let wait = REFRESH.saturating_sub(read_at.elapsed()).min(Duration::from_millis(200));
        if event::poll(wait)?
            && let Event::Key(k) = event::read()?
            && k.kind == KeyEventKind::Press
            && w.key(k)
        {
            return Ok(());
        }
        if read_at.elapsed() >= REFRESH {
            read_at = Instant::now();
            w.take(read());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gruntas_client::board::{sort, Scope, Session};
    use gruntas_client::status::TaskState;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn now() -> jiff::Timestamp {
        "2026-12-14T12:00:00Z".parse().unwrap()
    }

    fn s(id: &str, title: &str) -> Session {
        Session { id: id.into(), title: Some(title.into()), project: Some("github.com/acme/app".into()), state: TaskState::Working, live: true, steerable: true, last_activity: Some(now() - jiff::SignedDuration::from_secs(60)), machine_name: "arch".into(), branch: Some("main".into()), ..Session::default() }
    }

    fn view(sessions: &[Session]) -> View {
        sort(sessions, Scope { project: None, this_machine_only: true }, now())
    }

    fn screen(w: &Watch) -> String {
        let mut t = Terminal::new(TestBackend::new(100, 20)).unwrap();
        t.draw(|f| w.draw(f)).unwrap();
        let b = t.backend().buffer();
        (0..b.area.height).map(|y| (0..b.area.width).map(|x| b[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    const ID: &str = "0123abcd-0123-4567-89ab-0123456789ab";

    #[test]
    fn r_brd_8_the_board_is_drawn_with_its_header_and_keys() {
        let w = Watch::new(vec!["gruntas · arch · this machine only".into()], view(&[s(ID, "fix the flaky test"), Session { turn_ended: true, ..s("b", "bump rails") }]), String::new());
        let text = screen(&w);
        assert!(text.starts_with("gruntas · arch · this machine only"), "{text}");
        let ready = text.lines().position(|l| l == "READY 1").unwrap();
        let running = text.lines().position(|l| l == "RUNNING 1").unwrap();
        assert!(ready < running && text.contains("\"bump rails\"") && text.contains("\"fix the flaky test\""), "{text}");
        assert_eq!(text.lines().last(), Some(FOOTER));
    }

    #[test]
    fn r_brd_8_enter_opens_a_rows_details_and_esc_closes_them() {
        let mut w = Watch::new(vec!["h".into()], view(&[s("a", "first"), s(ID, "second")]), String::new());
        // Most recent first; equal ages by id: "0123…" then "a".
        assert!(!w.key(KeyEvent::from(KeyCode::Down)));
        assert!(!w.key(KeyEvent::from(KeyCode::Enter)));
        let text = screen(&w);
        assert!(text.contains("details · Esc closes") && text.contains("session   a") && text.contains("branch    main"), "{text}");
        assert!(text.contains("attach    -"), "an id of no session shape gets no command: {text}");
        w.key(KeyEvent::from(KeyCode::Esc));
        w.key(KeyEvent::from(KeyCode::Up));
        w.key(KeyEvent::from(KeyCode::Enter));
        let text = screen(&w);
        assert!(text.contains(&format!("attach    gruntas sessions attach {ID}")), "{text}");
        assert!(w.key(KeyEvent::from(KeyCode::Char('q'))));
    }

    #[test]
    fn r_brd_8_a_new_read_is_drawn_and_keeps_the_choice() {
        let mut w = Watch::new(vec!["h".into()], view(&[s("a", "first"), s("b", "second")]), String::new());
        w.key(KeyEvent::from(KeyCode::Down));
        assert_eq!(w.chosen.as_deref(), Some("b"));
        w.set_view(view(&[s("b", "second"), Session { state: TaskState::InputRequired, ..s("c", "now asks") }]));
        let text = screen(&w);
        assert!(text.contains("NEEDS YOU 1") && text.contains("\"now asks\"") && !text.contains("\"first\""), "{text}");
        assert_eq!(w.chosen.as_deref(), Some("b"), "the choice stays on its row");
    }

    #[test]
    fn r_brd_8_the_refusal_is_one_line_naming_gruntas_status() {
        assert_eq!(REFUSAL.lines().count(), 1);
        assert!(REFUSAL.contains("gruntas status prints the board once") && REFUSAL.contains("80×20"));
        assert_eq!(refusal(true, true, true, (80, 20)), None);
        for (human, tty, stdin, size) in [(true, true, true, (79, 20)), (true, true, true, (80, 19)), (false, true, true, (200, 50)), (true, false, true, (200, 50)), (true, true, false, (200, 50))] {
            assert_eq!(refusal(human, tty, stdin, size), Some(REFUSAL), "{human} {tty} {stdin} {size:?}");
        }
    }

    #[test]
    fn r_brd_8_an_attention_line_is_its_own_line_and_a_failed_read_keeps_the_board() {
        let mut w = Watch::new(vec!["gruntas · arch · this machine only".into(), "the gruntas daemon is not running here".into()], view(&[s("a", "first")]), "No agents yet.".into());
        let text = screen(&w);
        assert_eq!(text.lines().nth(1), Some("the gruntas daemon is not running here"), "{text}");
        w.take(Err("the board can't be read: offline".into()));
        let text = screen(&w);
        assert!(text.contains("\"first\"") && text.lines().nth(1) == Some("the board can't be read: offline"), "{text}");
        w.take(Ok((vec!["h".into()], view(&[]), "No agents on app yet.".into())));
        assert!(screen(&w).contains("No agents on app yet."));
        assert!(w.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)), "Ctrl-C quits");
    }

    #[test]
    fn d14_details_are_sanitised() {
        let mut evil = s("x", "t");
        evil.summary = Some("\u{1b}]52;c;Zm9v\u{7}ok".into());
        let v = view(&[evil]);
        let lines = details(&v.rows(Group::Running)[0], 60);
        assert!(lines.iter().all(|l| !l.chars().any(char::is_control)), "{lines:?}");
    }

    /// R-BRD-8: a panic, in a build that aborts too, puts the terminal back
    /// from the panic hook, before anything is printed.
    #[test]
    fn r_brd_8_the_panic_hook_restores_the_terminal() {
        static RESTORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        fn restore() {
            RESTORED.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let before = std::panic::take_hook();
        restore_on_panic(restore);
        let caught = std::panic::catch_unwind(|| {
            let mut t = Terminal::new(TestBackend::new(100, 20)).unwrap();
            t.draw(|_| panic!("a bug while drawing")).unwrap();
        });
        std::panic::set_hook(before);
        assert!(caught.is_err());
        assert!(RESTORED.load(std::sync::atomic::Ordering::SeqCst), "the hook put the terminal back");
    }

    /// R-BRD-8: a panic while drawing still puts the terminal back.
    #[test]
    fn r_brd_8_a_panic_while_drawing_restores_the_terminal() {
        let restored = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = restored.clone();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _restore = Restore(move || r.store(true, std::sync::atomic::Ordering::SeqCst));
            let mut t = Terminal::new(TestBackend::new(100, 20)).unwrap();
            t.draw(|_| panic!("a bug while drawing")).unwrap();
        }));
        assert!(caught.is_err());
        assert!(restored.load(std::sync::atomic::Ordering::SeqCst), "the terminal was put back");
    }
}
