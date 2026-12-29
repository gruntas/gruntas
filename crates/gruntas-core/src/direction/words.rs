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
//! phrase routing matched in it (by its byte range), capitalised, at most [`MAX_TITLE`]
//! characters, cut on a word. Only what opens it to say it is new work
//! ("new work:") goes. It is never rewritten: no word is changed, added or
//! reordered. That one string is used in status, the route line, Telegram,
//! and attach: [`title`]. A PR's title is the same one, carried on to more
//! of the sentence's whole words where it was cut: [`pr_title`].

/// The most characters a title has (D7).
pub const MAX_TITLE: usize = 40;
/// The most characters a PR's title has: what GitHub shows of one in a list.
pub const MAX_PR_TITLE: usize = 72;
/// The most of a PR's title that is one long word (a link): GitHub takes no
/// title over 256.
const MAX_PR_WORD: usize = 200;

/// The words that mean a session in any input (D6), singular and plural.
pub const SESSION_WORDS: [&str; 8] = ["session", "sessions", "work", "works", "task", "tasks", "agent", "agents"];

/// The words that name nothing in a sentence: articles, pronouns,
/// prepositions and the politeness around a request.
pub const STOP_WORDS: [&str; 52] = [
    "a", "an", "the", "this", "that", "these", "those", "it", "its", "my", "our", "your", "me", "us", "i", "we", "you", "in", "on", "at", "to", "for", "of",
    "with", "from", "into", "onto", "about", "and", "or", "then", "so", "just", "please", "pls", "can", "could", "would", "will", "should", "let", "lets",
    "let's", "is", "are", "be", "do", "some", "one", "there", "here", "now",
];

/// Whether `word` means a session (D6), in any case, and as a possessive
/// ("agent's", "task’s").
pub fn is_session_word(word: &str) -> bool {
    let w = word.to_lowercase();
    let w = w.strip_suffix("'s").or_else(|| w.strip_suffix("\u{2019}s")).unwrap_or(&w);
    SESSION_WORDS.contains(&w)
}

/// Whether `word` is a stop word, in any case.
pub fn is_stop_word(word: &str) -> bool {
    let w = word.to_lowercase();
    STOP_WORDS.contains(&w.as_str())
}

/// Whether `c` is part of a word: a letter, a digit, or `-`, `_`, `.` and
/// `'` (`auth-flow`, `serde_json`, `1.0.140`, `gruntas.dev`, `don't`), or a
/// joiner (U+200C, U+200D), which [`clean`] keeps only inside a word of a
/// script that uses one, or inside an emoji, so a title and its words
/// agree.
pub fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '\'') || JOINERS.contains(&c)
}

/// The words of `sentence` that name something, lower case, in order: the
/// sentence cleaned as a title is ([`clean`]: `check‌out` is `checkout`
/// here too), split on anything but [`in_word`], each word's own `-_.'` at its edges gone,
/// less the stop words and the session words. A sentence of none ("do it")
/// names nothing: such a session is named by a reply, the focus or a
/// pick-one.
pub fn content_words(sentence: &str) -> Vec<String> {
    clean(sentence)
        .split(|c: char| !in_word(c))
        .map(|w| w.trim_matches(|c: char| matches!(c, '-' | '_' | '.' | '\'') || JOINERS.contains(&c)).to_lowercase())
        .filter(|w| !w.is_empty() && !is_stop_word(w) && !is_session_word(w))
        .collect()
}

/// The title of a session started on `sentence` (D7).
///
/// 1. `project_span` is the byte range of `sentence` that named the
///    project, as routing matched it (U02): that one range is removed,
///    never a search for the phrase's text. A range out of bounds, off a
///    character boundary, empty, or inside a word (`-_.'` are in a word
///    between letters or digits) removes nothing.
/// 2. Control and format characters (ESC, bidirectional overrides,
///    zero-width) go as `lists::clean` drops them, save U+200C and U+200D
///    between two characters of a script that uses them (Arabic, Syriac,
///    the Indic scripts, Tibetan, Myanmar, Khmer, Mongolian), letters or
///    marks, or between an emoji and an emoji or one of the symbols
///    emoji sequences draw on (arrows, technical, dingbats), where they
///    are part of a word (Persian) or of one emoji (a family): no word is
///    changed. Anywhere else a joiner goes: between ASCII letters
///    (`check‌out` is `checkout`), Cyrillic, Greek, CJK, punctuation or two
///    plain symbols, so no title looks like another's yet names apart.
///    Whitespace runs are one space ([`clean`]).
/// 3. Where the range was removed the two sides are joined, with no space
///    before `,` `.` `;` `:` `!` `?` `)`. The debris of the removal goes:
///    an emptied `()` or `[]`, and a separator doubled across the join
///    (`fix it, in gruntas, now` is `Fix it, now`). Only an edge the
///    removal left is tidied: the separators at the start of what follows
///    a removed lead (`,` `.` `;` `:` `!` `?` `)` `-`), or at the end of
///    what precedes a removed tail (`,` `;` `:` `-` `(`). The sentence's
///    own edges stay.
/// 4. What opens it only to say it is new work goes: "new work:", "new
///    task -", "a separate session:" ([`unlabelled`]).
/// 5. Its first letter is capitalised, when it has a one-letter capital
///    (`ß` stays `ß`).
/// 6. It is cut to at most [`MAX_TITLE`] characters on a word, never
///    splitting a combining mark from its letter or an emoji sequence;
///    the separators the cut leaves at the end (`,` `;` `:` `-` `(`) go
///    with it. When the whole words that fit leave no letter or digit
///    (`- ` before a long word), it is the first 40 characters instead;
///    when those are all separators too (a pasted `-----` rule), the title
///    starts at the sentence's first letter or digit.
///
/// When the removal leaves nothing with a letter or digit in it ("in
/// gruntas!"), the untouched sentence is the title. The title is empty
/// only when the sentence has nothing printable, which `Request::unfit`
/// refuses.
pub fn title(sentence: &str, project_span: Option<std::ops::Range<usize>>) -> String {
    let whole = || clean(sentence);
    let less = project_span.filter(|r| removable(sentence, r)).map(|r| joined(clean(&sentence[..r.start]), clean(&sentence[r.end..])));
    let base = less.filter(|s| s.chars().any(char::is_alphanumeric)).unwrap_or_else(whole);
    let base = unlabelled(&base);
    let t = cut(&capitalised(base), MAX_TITLE);
    match base.find(char::is_alphanumeric) {
        Some(at) if !t.chars().any(char::is_alphanumeric) => cut(&capitalised(&base[at..]), MAX_TITLE),
        _ => t,
    }
}

/// What a sentence says of itself before it says the work ([`unlabelled`]):
/// the words that make a session word new work.
const NEW: [&str; 3] = ["new", "separate", "another"];
/// Words that may stand before those: "start a new session: …".
const BEFORE_NEW: [&str; 7] = ["please", "pls", "ok", "okay", "start", "a", "some"];
const DASHES: [char; 3] = ['-', '\u{2013}', '\u{2014}'];

/// `s` less what opens it only to say it is new work: "new work: fix it",
/// "New task - fix it" and "new: fix it" are "fix it". Only where a colon, a
/// comma or a dash on its own sets it off ("new session handling" stays
/// whole), and after "new" alone only a colon does. "Separate" may be the
/// work itself ("separate: header, footer", "separate work: home, office"),
/// so it goes only with a word that is never what is separated. All of `s`
/// when nothing to read is left after it.
fn unlabelled(s: &str) -> &str {
    // The next word, and what follows it.
    fn word(s: &str) -> (String, &str) {
        let s = s.trim_start();
        let (w, rest) = s.split_at(s.find(|c: char| !c.is_alphabetic()).unwrap_or(s.len()));
        (w.to_lowercase(), rest)
    }
    let (mut w, mut rest) = word(s);
    while BEFORE_NEW.contains(&w.as_str()) {
        (w, rest) = word(rest);
    }
    if !NEW.contains(&w.as_str()) {
        return s;
    }
    let (kind, past) = word(rest);
    let named = is_session_word(&kind) && (w.as_str(), kind.as_str()) != ("separate", "work");
    if named {
        rest = past;
    }
    let mark = rest.trim_start();
    let work = match mark.chars().next() {
        Some(':') if named || w == "new" => &mark[1..],
        Some(',') if named => &mark[1..],
        // A dash inside a word ("new-session") sets nothing off.
        Some(c) if named && DASHES.contains(&c) && mark.len() < rest.len() => mark.trim_start_matches(DASHES),
        _ => return s,
    };
    if work.chars().any(char::is_alphanumeric) { work.trim_start() } else { s }
}

/// The title of the PR of a session titled `title`, started on `asked`: that
/// title, and only where it was cut, more of the sentence, on whole words, at
/// most [`MAX_PR_TITLE`] characters. A first word longer than that (a link)
/// stays whole.
pub fn pr_title(title: &str, asked: Option<&str>) -> String {
    let short = clean(title);
    let full = asked.map(clean).map(|a| capitalised(unlabelled(&a))).filter(|f| cut(f, MAX_TITLE) == short);
    let Some(full) = full else { return short };
    let first = full.split(' ').next().unwrap_or_default();
    if first.chars().count() > MAX_PR_TITLE { cut(first, MAX_PR_WORD) } else { cut(&full, MAX_PR_TITLE) }
}

/// `left` and `right`, the two sides of a removed range, joined: an
/// emptied bracket pair and a separator doubled across the join gone, and
/// only the edge the removal left tidied.
fn joined(mut left: String, mut right: String) -> String {
    for (open, close) in [('(', ')'), ('[', ']')] {
        if left.ends_with(open) && right.starts_with(close) {
            left.pop();
            right.remove(0);
            left = left.trim_end().to_string();
            right = right.trim_start().to_string();
        }
    }
    let ends_sep = left.ends_with([',', ';', ':']);
    if ends_sep && right.starts_with([',', ';', ':']) {
        right = right[1..].trim_start().to_string();
    } else if ends_sep && right.starts_with(['.', '!', '?']) {
        left.pop();
    }
    match (left.is_empty(), right.is_empty()) {
        (true, _) => right.trim_start_matches(|c: char| LEAD.contains(&c) || c == ' ').to_string(),
        (false, true) => left.trim_end_matches(|c: char| TAIL.contains(&c) || c == ' ').to_string(),
        (false, false) if right.starts_with(GLUE) => format!("{left}{right}"),
        (false, false) => format!("{left} {right}"),
    }
}

/// The zero-width non-joiner and joiner.
const JOINERS: [char; 2] = ['\u{200C}', '\u{200D}'];

/// Whether `c` is in a script that uses joiners.
fn joining_script(c: char) -> bool {
    matches!(c as u32,
        0x0600..=0x074F | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF | 0x10EC0..=0x10EFF // Arabic, Syriac
        | 0x0900..=0x0DFF // the Indic scripts
        | 0x0F00..=0x0FFF | 0x1000..=0x109F | 0x1780..=0x18AF) // Tibetan, Myanmar, Khmer, Mongolian
}

/// Whether `c` is an emoji, or emoji's variation selector.
fn emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0xFE0F)
}

/// Whether `c` is in a symbol block emoji sequences draw on (arrows,
/// technical, dingbats): joined only beside an emoji.
fn emoji_symbol(c: char) -> bool {
    matches!(c as u32, 0x2190..=0x21FF | 0x2300..=0x23FF | 0x2600..=0x27BF | 0x2B00..=0x2BFF)
}

/// Whether a joiner between `a` and `b` can be part of a word or an
/// emoji: both in a script that uses joiners, or an emoji beside an emoji
/// or one of their symbols. Never between two plain symbols (`→‍→`). So a
/// minimally-qualified ZWJ sequence of symbols only (no emoji and no
/// U+FE0F beside the joiner) loses its joiner and shows as two glyphs:
/// cosmetic, no word is changed.
fn joins(a: char, b: char) -> bool {
    (joining_script(a) && joining_script(b)) || (emoji(a) && (emoji(b) || emoji_symbol(b))) || (emoji_symbol(a) && emoji(b))
}

/// `s` on one line, as `lists::clean` cleans it, keeping a joiner only
/// between two characters [`joins`] joins: the one cleaning of a title, of
/// a title anywhere it is echoed (`failure::crashed`), and of the words
/// naming matches ([`content_words`]).
pub(crate) fn clean(s: &str) -> String {
    let refused = |c: char| c.is_control() || crate::device_chain::refused_in_name(c);
    let joinable = |a: char, b: char| joins(a, b) && !refused(a) && !refused(b);
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, '\n' | '\r' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(' ');
        } else if JOINERS.contains(&c) {
            if let (Some(a), Some(&b)) = (out.chars().next_back(), chars.get(i + 1)) && joinable(a, b) {
                out.push(c);
            }
        } else if !refused(c) {
            out.push(c);
        }
    }
    one_line(&out)
}

/// What a title glues to the word before it, with no space.
const GLUE: [char; 7] = [',', '.', ';', ':', '!', '?', ')'];
/// What goes from the start of what follows a removed lead.
const LEAD: [char; 8] = [',', '.', ';', ':', '!', '?', ')', '-'];
/// What goes from the end of what precedes a removed tail, or a cut.
const TAIL: [char; 5] = [',', ';', ':', '-', '('];

/// Whether `range` of `sentence` can be removed: in bounds, on character
/// boundaries, not empty, and not inside a word. A `-_.'` next to it is
/// inside a word only when a letter or digit is on its far side:
/// "gruntas.dev" is one word, "gruntas. Fix" is not.
fn removable(sentence: &str, range: &std::ops::Range<usize>) -> bool {
    let (a, b) = (range.start, range.end);
    let joins = |mut side: Box<dyn Iterator<Item = char> + '_>| match side.next() {
        Some(c) if c.is_alphanumeric() => true,
        Some(c) if in_word(c) => side.next().is_some_and(char::is_alphanumeric),
        _ => false,
    };
    a < b && b <= sentence.len() && sentence.is_char_boundary(a) && sentence.is_char_boundary(b) && !joins(Box::new(sentence[..a].chars().rev())) && !joins(Box::new(sentence[b..].chars()))
}

/// `s` with each run of whitespace one space, trimmed.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `s` with its first letter upper case, when that is one letter.
fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(first) => {
            let mut up = first.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => std::iter::once(u).chain(c).collect(),
                _ => s.to_string(),
            }
        }
        None => String::new(),
    }
}

/// Whether `c` belongs to the character before it: a combining mark, a
/// variation selector, or an emoji skin-tone modifier.
fn attaches(c: char) -> bool {
    unicode_normalization::char::is_combining_mark(c) || matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0100}'..='\u{E01EF}')
}

/// `s` cut to at most `most` characters on a word: the whole words that
/// fit, or the first word's first `most` characters when even it does not,
/// backed off so no mark is cut from its letter.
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
    let tidy = |t: &str| t.trim_end_matches(|c: char| TAIL.contains(&c) || c == ' ').to_string();
    let words = tidy(&out);
    if words.chars().any(char::is_alphanumeric) {
        return words;
    }
    // Nothing to read in the whole words: the first characters instead,
    // backed off so no mark leaves its letter and no emoji sequence its
    // parts.
    let chars: Vec<char> = s.chars().collect();
    let mut n = most;
    while n > 1 && (attaches(chars[n]) || JOINERS.contains(&chars[n]) || JOINERS.contains(&chars[n - 1])) {
        n -= 1;
    }
    let first: String = chars[..n].iter().collect();
    match tidy(&first) {
        t if t.is_empty() => first.trim_end().to_string(),
        t => t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The byte range of the last `phrase` in `sentence`, as a router that
    /// matched it there would hand it.
    fn at(sentence: &str, phrase: &str) -> Option<std::ops::Range<usize>> {
        sentence.rfind(phrase).map(|i| i..i + phrase.len())
    }

    fn t(sentence: &str, phrase: &str) -> String {
        title(sentence, at(sentence, phrase))
    }

    /// D7: the person's own words, less the project phrase, capitalised.
    #[test]
    fn d7_a_title_is_the_sentence_less_the_project_phrase_capitalised() {
        assert_eq!(t("fix the flaky login test in gruntas", "in gruntas"), "Fix the flaky login test");
        assert_eq!(t("in gruntas, fix the flaky login test", "in gruntas"), "Fix the flaky login test");
        assert_eq!(t("fix the bug in Gruntas, then ship it", "in Gruntas"), "Fix the bug, then ship it");
        assert_eq!(t("on the cloud repo add a health check", "on the cloud repo"), "Add a health check");
        assert_eq!(title("add a health check", None), "Add a health check");
        assert_eq!(t("add a health check", "in gruntas"), "Add a health check", "a phrase not there takes nothing");
        assert_eq!(t("In gruntas. Fix the test", "In gruntas"), "Fix the test");
        assert_eq!(t("in gruntas - fix the test", "in gruntas"), "Fix the test");
    }

    /// D7: the removal leaves no debris: an emptied bracket pair, or a
    /// separator doubled across the join.
    #[test]
    fn d7_a_removal_leaves_no_debris() {
        assert_eq!(t("fix the bug (in gruntas) now", "in gruntas"), "Fix the bug now");
        assert_eq!(t("fix the bug [in gruntas] now", "in gruntas"), "Fix the bug now");
        assert_eq!(t("fix it, in gruntas, now", "in gruntas"), "Fix it, now");
        assert_eq!(t("fix it; in gruntas: now", "in gruntas"), "Fix it; now");
        assert_eq!(t("fix it, in gruntas.", "in gruntas"), "Fix it.");
        assert_eq!(t("(in gruntas) fix it", "in gruntas"), "Fix it");
        assert_eq!(t("fix it (in gruntas)", "in gruntas"), "Fix it");
        // The sentence's own brackets stay.
        assert_eq!(t("fix the bug (the flaky one) in gruntas", "in gruntas"), "Fix the bug (the flaky one)");
    }

    /// OC11: what opens a sentence only to say it is new work is no part of
    /// its title; the same words saying what the work is are.
    #[test]
    fn oc11_a_title_drops_what_only_says_it_is_new_work() {
        for s in ["new work: fix the login test", "New work : fix the login test", "new task - fix the login test", "new session \u{2014} fix the login test", "new: fix the login test", "please start a new session: fix the login test", "a separate task: fix the login test", "new work, fix the login test", "another agent: fix the login test"] {
            assert_eq!(title(s, None), "Fix the login test", "{s}");
        }
        assert_eq!(t("new work in gruntas: fix the login test", "in gruntas"), "Fix the login test");
        assert_eq!(t("in gruntas, new work: fix the login test", "in gruntas"), "Fix the login test");
        for s in ["New session handling for the login", "New, faster cache", "Separate: header, footer", "Separate work: home, office", "Separate - header, footer", "New - header","New-tab button is broken", "Work: hours are wrong", "A new look for the hero", "New work", "New work:", "Fix new work: it hangs"] {
            assert_eq!(title(s, None), s, "{s}");
        }
    }

    /// OC11: a PR's title is whole words: the session's, and where that was
    /// cut, more of what was asked.
    #[test]
    fn oc11_a_prs_title_is_whole_words() {
        let asked = "new work: refactor the session store so every write goes through one lock, and say so in the docs of each of its callers";
        let short = title(asked, None);
        assert_eq!(short, "Refactor the session store so every");
        assert_eq!(pr_title(&short, Some(asked)), "Refactor the session store so every write goes through one lock, and say");
        assert_eq!(pr_title("Fix the login test", Some("fix the login test")), "Fix the login test");
        // The project phrase went, from the end or the middle: the title as
        // it is.
        assert_eq!(pr_title("Fix the login test", Some("fix the login test in gruntas")), "Fix the login test");
        assert_eq!(pr_title("Fix the bug, then ship it", Some("fix the bug in gruntas, then ship it")), "Fix the bug, then ship it");
        assert_eq!(pr_title("Fix the login test", None), "Fix the login test");
        // One word longer than a title is cut in the title, never here.
        let link = format!("https://example.com/{}", "a".repeat(70));
        let asked = format!("{link} is broken");
        assert!(title(&asked, None).chars().count() == MAX_TITLE);
        assert_eq!(pr_title(&title(&asked, None), Some(&asked)), format!("H{}", &link[1..]));
    }

    /// D7: only the range routing matched goes, and only on word
    /// boundaries where `-_.'` are inside a word. The reviewers' cases.
    #[test]
    fn d7_only_the_matched_range_goes() {
        // The router matched the last "in gruntas", not "in gruntas-web".
        assert_eq!(t("fix sign in gruntas-web flow in gruntas", "in gruntas"), "Fix sign in gruntas-web flow");
        // "gruntas.dev" is one word: a range inside it removes nothing.
        let s = "fix it in gruntas.dev please";
        assert_eq!(title(s, Some(7..17)), "Fix it in gruntas.dev please");
        assert_eq!(title(s, Some(7..21)), "Fix it please");
        // Glue only before , . ; : ! ? ): a ( or ` keeps its space.
        assert_eq!(t("fix the bug in gruntas (the flaky one)", "in gruntas"), "Fix the bug (the flaky one)");
        assert_eq!(t("bump the deps in gruntas `serde` first", "in gruntas"), "Bump the deps `serde` first");
        assert_eq!(t("fix the bug in gruntas; then ship", "in gruntas"), "Fix the bug; then ship");
        // A range out of bounds, off a boundary, or empty removes nothing.
        assert_eq!(title("fix it", Some(3..99)), "Fix it");
        assert_eq!(title("éclair it", Some(1..3)), "Éclair it");
        assert_eq!(title("fix it", Some(3..3)), "Fix it");
        // Word boundaries: "in app" is not inside "within apps".
        assert_eq!(title("work within apps", Some(9..15)), "Work within apps");
    }

    /// D7: never rewritten. Spelling, case past the first letter, and
    /// punctuation stay as typed, the sentence's own edges too: only an
    /// edge a removal or the cut left is tidied.
    #[test]
    fn d7_a_title_is_never_rewritten() {
        assert_eq!(title("pls fix teh bug in the API!!", None), "Pls fix teh bug in the API!!");
        assert_eq!(title("Make `gruntas status` faster", None), "Make `gruntas status` faster");
        assert_eq!(title("éclair the cache", None), "Éclair the cache");
        assert_eq!(title("--no-verify is being used in hooks", None), "--no-verify is being used in hooks");
        assert_eq!(title("-1 exit code from make", None), "-1 exit code from make");
        assert_eq!(title("--dry-run flag is broken", None), "--dry-run flag is broken");
        assert_eq!(title(": odd start", None), ": odd start");
        // No one-letter capital: as typed.
        assert_eq!(title("ßtraße sorting", None), "ßtraße sorting");
    }

    /// D7: a removal that leaves nothing to read falls back to the
    /// untouched sentence; a title is empty only for a sentence with
    /// nothing printable.
    #[test]
    fn d7_a_degenerate_removal_keeps_the_sentence() {
        assert_eq!(t("in gruntas!", "in gruntas"), "In gruntas!");
        assert_eq!(t("gruntas", "gruntas"), "Gruntas");
        assert_eq!(t("in gruntas, ...", "in gruntas"), "In gruntas, ...");
        assert_eq!(title("---", None), "---");
        assert_eq!(title("", None), "");
        assert_eq!(title("\u{200b}\u{1b}", None), "");
    }

    /// D7: the title holds no control or format character (ESC, bidi
    /// overrides, zero-width), and keeps every word.
    #[test]
    fn d7_a_title_holds_no_control_or_format_character() {
        assert_eq!(title("fix \u{1b}[2Jthe bug", None), "Fix [2Jthe bug");
        assert_eq!(title("fix the \u{202e}gub\u{202c} now", None), "Fix the gub now");
        assert_eq!(title("fix\u{200b}it", None), "Fixit");
        // A joiner between letters or emoji is part of the word.
        assert_eq!(title("می\u{200c}خواهم fix", None), "می\u{200c}خواهم fix");
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        assert_eq!(title(&format!("{family} fix the avatar"), None), format!("{family} fix the avatar"));
        // A head shaking: an emoji joined to an arrow stays one emoji.
        let shake = "\u{1f642}\u{200d}\u{2194}\u{fe0f}";
        assert_eq!(title(&format!("{shake} fix the avatar"), None), format!("{shake} fix the avatar"));
        // Two plain arrows are not an emoji: no joiner kept.
        assert_eq!(title("\u{2192}\u{200d}\u{2192} fix", None), "\u{2192}\u{2192} fix");
        assert_eq!(title("a\u{200d}\u{2192} fix", None), "A\u{2192} fix");
        // A flag drawn from a symbol: an emoji, its selector, then a symbol.
        let trans = "\u{1f3f3}\u{fe0f}\u{200d}\u{26a7}\u{fe0f}";
        assert_eq!(title(&format!("{trans} fix"), None), format!("{trans} fix"));
        // Arabic Extended-B is a script that joins.
        assert_eq!(title("\u{0870}\u{200c}\u{0871} fix", None), "\u{0870}\u{200c}\u{0871} fix");
        // Anywhere else it goes, between ASCII letters too: no look-alike.
        assert_eq!(title("\u{200d}fix \u{200c} it\u{200d}", None), "Fix it");
        assert_eq!(title("check\u{200c}out totals", None), "Checkout totals");
        assert_eq!(content_words(&title("check\u{200c}out totals", None)), ["checkout", "totals"]);
        // A kept joiner is inside a word for naming too: the title's word
        // is one word, as typed.
        assert_eq!(content_words("می\u{200c}خواهم"), ["می\u{200c}خواهم"]);
        // Typed words are cleaned as the title is: the raw sentence names
        // the title's `checkout`.
        assert_eq!(content_words("check\u{200c}out totals"), ["checkout", "totals"]);
        // A script with no use for a joiner, or punctuation, keeps none.
        for (raw, want) in [("при\u{200c}вет", "Привет"), ("αβ\u{200d}γ", "Αβγ"), ("修\u{200c}复", "修复"), ("«\u{200c}»", "«»")] {
            assert_eq!(title(raw, None), want, "{raw:?}");
        }
        // Devanagari: a joiner after a virama (a mark) is part of the word.
        assert_eq!(title("क्\u{200d}ष fix", None), "क्\u{200d}ष fix");
        assert_eq!(t("fix the bug\u{200d} in gruntas", "in gruntas"), "Fix the bug");
        let s = "\u{1b}]0;x\u{7} fix it in gruntas";
        let tt = t(s, "in gruntas");
        assert!(!tt.chars().any(|c| c.is_control() || crate::device_chain::refused_in_name(c)), "{tt:?}");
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
        // A combining mark is never cut from its letter.
        let marks = format!("{}e\u{301}tc", "x".repeat(39));
        assert_eq!(title(&marks, None), format!("X{}", "x".repeat(38)));
        let tone = format!("{}\u{1f44d}\u{1f3fd}", "x".repeat(39));
        assert_eq!(title(&tone, None), format!("X{}", "x".repeat(38)));
        let family = format!("{}\u{1f468}\u{200d}\u{1f469}", "x".repeat(38));
        assert_eq!(title(&family, None), format!("X{}", "x".repeat(37)), "no emoji sequence is cut");
        // Whole words that leave nothing to read: the first characters.
        let long = "a".repeat(45);
        assert_eq!(title(&format!("- {long}"), None), format!("- {}", "a".repeat(38)));
        assert_eq!(title(&format!("( {long}"), None), format!("( {}", "a".repeat(38)));
        assert!(!title(&format!("-- , {long}"), None).is_empty());
        // The first 40 characters all separators: from the first letter.
        assert_eq!(title(&format!("{}fix", "- ".repeat(21)), None), "Fix");
        assert_eq!(title(&format!("{} add the health check", "-".repeat(46)), None), "Add the health check");
        // Nothing but separators: as typed, never empty.
        assert_eq!(title(&"-".repeat(45), None), "-".repeat(40));
    }

    /// D7: one line, whatever was pasted.
    #[test]
    fn d7_a_title_is_one_line() {
        assert_eq!(title("  fix\nthe\t\tbug  ", None), "Fix the bug");
        assert_eq!(t("fix the bug\nin  gruntas", "in  gruntas"), "Fix the bug");
    }

    /// D6: work, task, agent and session mean the same thing, in any case
    /// and as a possessive.
    #[test]
    fn d6_work_task_agent_and_session_are_one_word() {
        for w in ["session", "Sessions", "WORK", "task", "Tasks", "agent", "agents", "agent's", "Task\u{2019}s"] {
            assert!(is_session_word(w), "{w}");
        }
        for w in ["project", "machine", "worker", "agentic", "tasking", "agent'"] {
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
        assert_eq!(content_words("check my agent's work, then the auth-flow session"), ["check", "auth-flow"]);
        assert_eq!(content_words("bump serde_json to 1.0.140."), ["bump", "serde_json", "1.0.140"]);
        assert!(content_words("the work on this").is_empty());
        assert!(content_words("Do it").is_empty(), "named by a reply, the focus or a pick-one");
    }
}
