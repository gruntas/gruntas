//! The words Direction reads and writes (D6, D7).
//!
//! **Session words (D6).** Screens say session. In any input, work, task,
//! agent and session mean the same thing: [`is_session_word`].
//!
//! **Stop words.** The words a sentence carries that name nothing:
//! [`is_stop_word`]. [`content_words`] is a sentence less both sets, the
//! words routing (U02) and naming (U02) match on.
//!
//! **Titles (D7).** A title is the person's own sentence, minus the project
//! phrase routing found in it, capitalised, at most [`MAX_TITLE`]
//! characters, cut on a word. It is never rewritten: no word is changed,
//! added or reordered. That one string is used in status, the route line,
//! Telegram, attach and the PR title: [`title`].

/// The most characters a title has (D7).
pub const MAX_TITLE: usize = 40;

/// The words that mean a session in any input (D6), singular and plural.
pub const SESSION_WORDS: [&str; 8] = ["session", "sessions", "work", "works", "task", "tasks", "agent", "agents"];

/// The words that name nothing in a sentence: articles, pronouns,
/// prepositions and the politeness around a request.
pub const STOP_WORDS: [&str; 52] = [
    "a", "an", "the", "this", "that", "these", "those", "it", "its", "my", "our", "your", "me", "us", "i", "we", "you", "in", "on", "at", "to", "for", "of",
    "with", "from", "into", "onto", "about", "and", "or", "then", "so", "just", "please", "pls", "can", "could", "would", "will", "should", "let", "lets",
    "let's", "is", "are", "be", "do", "some", "one", "there", "here", "now",
];

/// Whether `word` means a session (D6), in any case.
pub fn is_session_word(word: &str) -> bool {
    let w = word.to_lowercase();
    SESSION_WORDS.contains(&w.as_str())
}

/// Whether `word` is a stop word, in any case.
pub fn is_stop_word(word: &str) -> bool {
    let w = word.to_lowercase();
    STOP_WORDS.contains(&w.as_str())
}

/// The words of `sentence` that name something, lower case, in order: split
/// on anything but letters, digits, `-`, `_`, `.` and `'` inside a word,
/// less the stop words and the session words.
pub fn content_words(sentence: &str) -> Vec<String> {
    sentence
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '\'')))
        .map(|w| w.trim_matches(|c: char| matches!(c, '-' | '_' | '.' | '\'')).to_lowercase())
        .filter(|w| !w.is_empty() && !is_stop_word(w) && !is_session_word(w))
        .collect()
}

/// The title of a session started on `sentence` (D7): the sentence on one
/// line, less `project_phrase` (the words that named the project, as
/// routing found them, matched in any case on word boundaries), its first
/// letter capitalised, cut on a word to at most [`MAX_TITLE`] characters.
/// Only the separators the cut or the phrase leaves at an edge (`,` `;`
/// `:` `-`) go with it. A sentence that is nothing but the phrase keeps it.
pub fn title(sentence: &str, project_phrase: Option<&str>) -> String {
    let line = one_line(sentence);
    let less = project_phrase.map(one_line).filter(|p| !p.is_empty()).and_then(|p| without(&line, &p)).map(|s| tidy(&s)).filter(|s| !s.is_empty());
    let base = less.unwrap_or_else(|| tidy(&line));
    cut(&capitalised(&base), MAX_TITLE)
}

/// `s` with each run of whitespace one space, trimmed.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

const EDGE: [char; 5] = [',', ';', ':', '-', ' '];

/// `s` with the separators at its edges gone.
fn tidy(s: &str) -> String {
    s.trim_matches(|c: char| EDGE.contains(&c) || c.is_whitespace()).to_string()
}

/// `line` less the first `phrase` in it, matched in any case on word
/// boundaries; none when it is not there.
fn without(line: &str, phrase: &str) -> Option<String> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let want: Vec<char> = phrase.chars().collect();
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    for start in 0..chars.len() {
        if start + want.len() > chars.len() {
            break;
        }
        let before_ok = start == 0 || !chars[start - 1].1.is_alphanumeric();
        let after = start + want.len();
        let after_ok = after == chars.len() || !chars[after].1.is_alphanumeric();
        if before_ok && after_ok && chars[start..after].iter().zip(&want).all(|((_, a), b)| same(*a, *b)) {
            let from = chars[start].0;
            let to = chars.get(after).map_or(line.len(), |(i, _)| *i);
            let (left, right) = (line[..from].trim_end(), line[to..].trim_start());
            // "the bug in gruntas, then" is "the bug, then": no space
            // before the punctuation the phrase stood in front of.
            let joined = match right.chars().next() {
                Some(c) if c.is_ascii_punctuation() => format!("{left}{right}"),
                _ => format!("{left} {right}"),
            };
            return Some(one_line(&joined));
        }
    }
    None
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `s` cut to at most `most` characters on a word: the whole words that
/// fit, or the first word's first `most` characters when even it does not.
fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut out = String::new();
    for word in s.split(' ') {
        let len = out.chars().count() + usize::from(!out.is_empty()) + word.chars().count();
        if len > most {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        out = s.chars().take(most).collect();
    }
    tidy(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D7: the person's own words, less the project phrase, capitalised.
    #[test]
    fn d7_a_title_is_the_sentence_less_the_project_phrase_capitalised() {
        assert_eq!(title("fix the flaky login test in gruntas", Some("in gruntas")), "Fix the flaky login test");
        assert_eq!(title("in gruntas, fix the flaky login test", Some("in gruntas")), "Fix the flaky login test");
        assert_eq!(title("fix the bug in Gruntas, then ship it", Some("in gruntas")), "Fix the bug, then ship it");
        assert_eq!(title("on the cloud repo add a health check", Some("on the cloud repo")), "Add a health check");
        assert_eq!(title("add a health check", None), "Add a health check");
        assert_eq!(title("add a health check", Some("in gruntas")), "Add a health check", "a phrase not there takes nothing");
    }

    /// D7: never rewritten. Spelling, case past the first letter, and
    /// punctuation inside stay as typed.
    #[test]
    fn d7_a_title_is_never_rewritten() {
        assert_eq!(title("pls fix teh bug in the API!!", None), "Pls fix teh bug in the API!!");
        assert_eq!(title("Make `gruntas status` faster", None), "Make `gruntas status` faster");
        assert_eq!(title("éclair the cache", None), "Éclair the cache");
        // The phrase is matched on word boundaries: "in app" is not in "within apps".
        assert_eq!(title("work within apps", Some("in app")), "Work within apps");
    }

    /// D7: at most 40 characters, cut on a word.
    #[test]
    fn d7_a_title_is_at_most_40_characters_cut_on_a_word() {
        let t = title("refactor the session store so every write goes through one lock", None);
        assert_eq!(t, "Refactor the session store so every");
        assert!(t.chars().count() <= MAX_TITLE);
        let exactly = "abcdefghij abcdefghij abcdefghij abcdefg";
        assert_eq!(exactly.chars().count(), 40);
        assert_eq!(title(exactly, None), "Abcdefghij abcdefghij abcdefghij abcdefg");
        assert_eq!(title(&format!("{exactly} x"), None), "Abcdefghij abcdefghij abcdefghij abcdefg");
        assert_eq!(title(&format!("{exactly}h"), None), "Abcdefghij abcdefghij abcdefghij", "a word over the 40th character goes whole");
        // One word longer than a title: its first 40 characters.
        assert_eq!(title(&"x".repeat(50), None), format!("X{}", "x".repeat(39)));
        // The separator the cut leaves at the end goes with it.
        assert_eq!(title("fix the login page and the signup page, then the rest", None), "Fix the login page and the signup page");
        // Characters, not bytes.
        let wide = "ünïcödé wörds ärë cöüntëd äs chärs nöt bÿtës";
        assert!(title(wide, None).chars().count() <= MAX_TITLE);
        assert_eq!(title(wide, None), "Ünïcödé wörds ärë cöüntëd äs chärs nöt");
    }

    /// D7: one line, whatever was pasted.
    #[test]
    fn d7_a_title_is_one_line() {
        assert_eq!(title("  fix\nthe\t\tbug  ", None), "Fix the bug");
        assert_eq!(title("fix the bug\nin gruntas", Some("in  gruntas")), "Fix the bug");
    }

    /// D7: a sentence that is nothing but the phrase keeps it.
    #[test]
    fn d7_a_sentence_of_only_the_phrase_keeps_it() {
        assert_eq!(title("gruntas", Some("gruntas")), "Gruntas");
        assert_eq!(title("", None), "");
    }

    /// D6: work, task, agent and session mean the same thing, in any case.
    #[test]
    fn d6_work_task_agent_and_session_are_one_word() {
        for w in ["session", "Sessions", "WORK", "task", "Tasks", "agent", "agents"] {
            assert!(is_session_word(w), "{w}");
        }
        for w in ["project", "machine", "worker", "agentic", "tasking"] {
            assert!(!is_session_word(w), "{w}");
        }
    }

    /// D6: the stop words name nothing; the words that name a thing stay.
    #[test]
    fn d6_stop_words_name_nothing() {
        for w in ["the", "The", "a", "on", "please", "pls", "let's", "my"] {
            assert!(is_stop_word(w), "{w}");
        }
        for w in ["login", "gruntas", "codex", "fix", "test", "session"] {
            assert!(!is_stop_word(w), "{w}");
        }
        assert_eq!(content_words("Please continue the login task on gruntas"), ["continue", "login", "gruntas"]);
        assert_eq!(content_words("check my agent's work, then the auth-flow session"), ["check", "agent's", "auth-flow"]);
        assert_eq!(content_words("bump serde_json to 1.0.140."), ["bump", "serde_json", "1.0.140"]);
        assert!(content_words("the work on this").is_empty());
    }
}
