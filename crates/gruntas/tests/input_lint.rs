//! The input lint (CLI language D13, R-CLI-3): gruntas reads the keyboard
//! only through the three inputs, in `src/cli/input.rs`. Nothing else
//! names `inquire::`, reads a line or a key from the terminal, or reads
//! piped input except through `input::piped`. `MOVING` names the files not
//! moved yet, each with the ticket that moves it; it may only shrink, and
//! a file on it that no longer reads the keyboard fails until it comes off.

use std::path::{Path, PathBuf};

/// What reads the keyboard or piped input.
const READS: [&str; 6] = [
    "inquire::",
    ".read_line(",
    "event::read",
    "libc::read(0",
    "stdin().take(",
    "stdin().lock().take(",
];

/// `(file under src/, ticket)`: not moved yet.
const MOVING: &[(&str, &str)] = &[];

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Whether a source line reads the keyboard: outside a comment, it names
/// one of `READS`.
fn reads(line: &str) -> bool {
    let code = line.trim_start();
    !code.starts_with("//") && READS.iter().any(|r| code.contains(r))
}

/// `(file under src/, line number, line)` for every line that reads the
/// keyboard, outside comments and outside the input module.
fn readers() -> Vec<(String, usize, String)> {
    let mut files = Vec::new();
    walk(&src(), &mut files);
    let mut out = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(src())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "cli/input.rs" {
            continue;
        }
        for (i, line) in std::fs::read_to_string(&f).unwrap().lines().enumerate() {
            if reads(line) {
                out.push((rel.clone(), i + 1, line.trim().to_string()));
            }
        }
    }
    out
}

/// R-CLI-3: nothing outside the input module reads the keyboard, but the
/// files still moving.
#[test]
fn r_cli_3_the_keyboard_is_read_only_in_the_input_module() {
    let found = readers();
    let stray: Vec<String> = found
        .iter()
        .filter(|(f, ..)| !MOVING.iter().any(|(m, _)| m == f))
        .map(|(f, n, l)| format!("{f}:{n}: {l}"))
        .collect();
    assert!(
        stray.is_empty(),
        "read the keyboard through cli/input.rs (text, confirm, select, piped):\n{}",
        stray.join("\n")
    );
    for (file, ticket) in MOVING {
        assert!(
            found.iter().any(|(f, ..)| f == file),
            "{file} no longer reads the keyboard: take it off MOVING ({ticket})"
        );
    }
}

/// The lint as it runs fails a new `inquire::` outside the module, and
/// reads past comments.
#[test]
fn r_cli_3_the_lint_fails_a_new_inquire_outside_the_module() {
    assert!(reads("    let x = inquire::Text::new(\"Name\").prompt();"));
    assert!(reads("    std::io::stdin().lock().read_line(&mut line)?;"));
    assert!(reads("    if let Event::Key(k) = event::read()? {"));
    assert!(!reads("    // inquire:: is named in a comment"));
    assert!(!reads("    let stdin = std::io::stdin();"));
}
