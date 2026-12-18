//! Text a person, or a script reading a Problem's `fix_command`, runs as
//! it is in a POSIX shell. Anything that came from someone else — a peer's
//! name, a session's title, a chat's sentence — goes into such a command
//! only through here, never between double quotes, where `$(…)`, a
//! backtick or a `"` would run or break out.

/// `s` as one word for a POSIX shell: in single quotes, each of its own
/// quotes closed, escaped and reopened. Nothing inside single quotes is
/// expanded.
pub fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `s` as a command's last operand: [`quoted`], after `-- ` when it starts
/// with `-`, which the parser would otherwise read as a flag.
pub fn operand(s: &str) -> String {
    let dashes = if s.starts_with('-') { "-- " } else { "" };
    format!("{dashes}{}", quoted(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quoted_word_expands_nothing() {
        assert_eq!(quoted("studio"), "'studio'");
        assert_eq!(quoted("x'; id; '"), r"'x'\''; id; '\'''");
        assert_eq!(quoted("$(id)"), "'$(id)'");
        assert_eq!(quoted("a \"b\" `c`"), "'a \"b\" `c`'");
        assert_eq!(operand("--all"), "-- '--all'");
        assert_eq!(operand("fix it"), "'fix it'");
    }
}
