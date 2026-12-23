//! `gruntas status --watch` at a pseudo-terminal (CLI language D9,
//! R-CLI-9): the screen, drawn again, with its dim footer; a key pressed
//! is read by nothing; it ends cleanly. The debug build's
//! GRUNTAS_TEST_WATCH_FRAMES ends it after that many reads.

#[path = "common/pty.rs"]
mod pty;

use std::process::Command;
use std::time::Duration;

#[test]
fn r_cli_9_watch_redraws_the_screen_and_reads_no_keys() {
    let home = std::env::temp_dir().join(format!("gruntas-watch-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_gruntas"));
    c.args(["status", "--watch", "--all"])
        .env("HOME", &home)
        .env("GRUNTAS_HOME", home.join(".gruntas"))
        .env("NO_COLOR", "1")
        .env("TERM", "xterm")
        .env("GRUNTAS_TEST_WATCH_FRAMES", "2")
        .env("GRUNTAS_REGISTRY_URL", "http://127.0.0.1:9")
        .env_remove("CI")
        .current_dir(&home);
    let mut t = pty::Pty::spawn(c, 100, 30);
    assert!(
        t.wait_for("Ctrl-C to stop", Duration::from_secs(20))
            .is_some(),
        "{:?}",
        t.text()
    );
    // A key does nothing: the watch reads none.
    t.write(b"q");
    let status = t
        .wait(Duration::from_secs(20))
        .expect("ends after its frames");
    assert!(status.success(), "{:?}", t.text());
    let text = t.text();
    // Two reads, each drawn at least once: a second read happened.
    assert!(
        text.matches("\x1b[H\x1b[2J").count() >= 3,
        "redrawn: {text:?}"
    );
    assert!(
        text.contains("sessions · 1 machine") || text.contains("session · 1 machine"),
        "{text:?}"
    );
    let _ = std::fs::remove_dir_all(&home);
}
