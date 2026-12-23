//! The base's command-line reader, as `origin/main` (5d6726f2) has it, unchanged but for its
//! paths: `gruntas run pi`'s upload guard runs it first (`super`).

#![allow(dead_code, clippy::all)]

/// One simple command: its words with quoting taken off, which of them
/// the shell would still expand (`dynamic`), and whether it writes a file
/// through a redirection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Simple {
    pub words: Vec<String>,
    /// Parallel to `words`: the word had an unquoted `$`, a substitution, a
    /// brace or a glob character in it, so what the shell runs is not the
    /// text gruntas read.
    pub dynamic: Vec<bool>,
    pub writes: bool,
}

/// A command line, split the way the shell would run it: every simple
/// command, the ones inside substitutions included. `opaque` when gruntas
/// cannot say what it runs: a quote that never closes, an escape it does
/// not model, or a program name the shell would expand.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub commands: Vec<Simple>,
    pub opaque: bool,
}

/// Splits a command line into simple commands.
pub fn split(cmd: &str) -> Parsed {
    let mut out = Parsed::default();
    lex(cmd, &mut out, 0);
    // A program whose name the shell computes — `$X`, `$(printf rm)`,
    // `r{m,}`, `/bin/r?` — is not the program gruntas read, so no rule can
    // judge the line.
    for c in &out.commands {
        let mut forms = Vec::new();
        if deny_forms(&pairs(c), &mut forms, 0) {
            out.opaque = true;
        }
    }
    out
}

fn pairs(c: &Simple) -> Vec<(String, bool)> {
    c.words
        .iter()
        .cloned()
        .zip(c.dynamic.iter().copied().chain(std::iter::repeat(false)))
        .collect()
}

/// Every form `c` runs as, the ones a deny rule is matched against
/// (`deny_forms`): as written, with what only wraps a program stripped,
/// and what a shell, `eval` or `find -exec` runs from its arguments.
pub fn forms(c: &Simple) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    deny_forms(&pairs(c), &mut out, 0);
    out
}

/// Substitutions nested deeper than this are not followed; the line is
/// opaque instead.
const MAX_NESTING: usize = 8;

/// A word being read.
#[derive(Default)]
struct Word {
    text: String,
    started: bool,
    dynamic: bool,
}

/// Bash's `$'…'` (ANSI-C quoting) from just after the opening quote: its
/// text with the escapes decoded, and the index after the closing quote.
/// None when it never closes or uses an escape gruntas does not model — the
/// caller makes the line opaque rather than guess where it ends.
fn ansi_c(chars: &[char], mut i: usize) -> Option<(String, usize)> {
    let mut s = String::new();
    let hex = |chars: &[char], i: usize, max: usize| -> (u32, usize) {
        let mut v = 0u32;
        let mut n = 0;
        while n < max && chars.get(i + n).is_some_and(|c| c.is_ascii_hexdigit()) {
            v = v * 16 + chars[i + n].to_digit(16).unwrap_or(0);
            n += 1;
        }
        (v, n)
    };
    while i < chars.len() {
        match chars[i] {
            '\'' => return Some((s, i + 1)),
            '\\' => {
                let e = *chars.get(i + 1)?;
                i += 2;
                match e {
                    'a' => s.push('\u{7}'),
                    'b' => s.push('\u{8}'),
                    'e' | 'E' => s.push('\u{1b}'),
                    'f' => s.push('\u{c}'),
                    'n' => s.push('\n'),
                    'r' => s.push('\r'),
                    't' => s.push('\t'),
                    'v' => s.push('\u{b}'),
                    '\\' | '\'' | '"' | '?' => s.push(e),
                    '0'..='7' => {
                        let mut v = e.to_digit(8).unwrap_or(0);
                        let mut n = 0;
                        while n < 2 && chars.get(i).is_some_and(|c| ('0'..='7').contains(c)) {
                            v = v * 8 + chars[i].to_digit(8).unwrap_or(0);
                            i += 1;
                            n += 1;
                        }
                        s.push(char::from_u32(v)?);
                    }
                    'x' | 'u' | 'U' => {
                        let (v, n) = hex(
                            chars,
                            i,
                            match e {
                                'x' => 2,
                                'u' => 4,
                                _ => 8,
                            },
                        );
                        if n == 0 {
                            return None;
                        }
                        i += n;
                        s.push(char::from_u32(v)?);
                    }
                    // `\cX`, and anything else: not modelled.
                    _ => return None,
                }
            }
            c => {
                s.push(c);
                i += 1;
            }
        }
    }
    None
}

fn lex(cmd: &str, out: &mut Parsed, depth: usize) {
    if depth > MAX_NESTING {
        out.opaque = true;
        return;
    }
    let chars: Vec<char> = cmd.chars().collect();
    let mut cur = Simple::default();
    let mut w = Word::default();
    // The next word is a redirection's target, and whether it writes.
    let mut redirect: Option<bool> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                if chars.get(i + 1) == Some(&'\n') {
                    i += 2;
                    continue;
                }
                if let Some(n) = chars.get(i + 1) {
                    w.text.push(*n);
                }
                w.started = true;
                i += 2;
            }
            '\'' => i = single_quoted(&chars, i, &mut w, out),
            // `$'…'`: ANSI-C quoting, where `\'` does not end the string.
            '$' if chars.get(i + 1) == Some(&'\'') => {
                w.started = true;
                match ansi_c(&chars, i + 2) {
                    Some((s, next)) => {
                        w.text.push_str(&s);
                        i = next;
                    }
                    None => {
                        out.opaque = true;
                        i = chars.len();
                    }
                }
            }
            // `$"…"` is a double-quoted string the shell may translate: read
            // as one, and marked as what the shell decides.
            '"' | '$' if c == '"' || chars.get(i + 1) == Some(&'"') => {
                if c == '$' {
                    w.dynamic = true;
                    i += 1;
                }
                w.started = true;
                i = double_quoted(&chars, i + 1, &mut w, out, depth);
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                i = substitution(&chars, i, "$(…)", &mut w, out, depth)
            }
            '`' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|x| *x == '`')
                    .map(|e| i + 1 + e);
                let inner: String = chars[i + 1..end.unwrap_or(chars.len())].iter().collect();
                if end.is_none() {
                    out.opaque = true;
                }
                lex(&inner, out, depth + 1);
                // A command substitution, shown as the shell writes it: `…`.
                w.text.extend(['`', '…', '`']);
                w.started = true;
                w.dynamic = true;
                i = end.map_or(chars.len(), |e| e + 1);
            }
            '<' | '>' if chars.get(i + 1) == Some(&'(') => {
                i = substitution(&chars, i, "<(…)", &mut w, out, depth)
            }
            '>' | '<' => i = redirection(&chars, i, &mut w, &mut cur, &mut redirect),
            '&' if chars.get(i + 1) == Some(&'>') => {
                end_word(&mut w, &mut cur, &mut redirect);
                i += 2;
                if chars.get(i) == Some(&'>') {
                    i += 1;
                }
                redirect = Some(true);
            }
            ';' | '&' | '|' | '\n' | '(' | ')' => {
                end_word(&mut w, &mut cur, &mut redirect);
                end_command(&mut cur, out);
                i += 1;
            }
            '#' if !w.started => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            c if c.is_whitespace() => {
                end_word(&mut w, &mut cur, &mut redirect);
                i += 1;
            }
            c => {
                // Unquoted, these are the shell's to expand: a parameter,
                // a brace expansion, a glob.
                if matches!(c, '$' | '{' | '}' | '[' | '*' | '?') {
                    w.dynamic = true;
                }
                w.text.push(c);
                w.started = true;
                i += 1;
            }
        }
    }
    end_word(&mut w, &mut cur, &mut redirect);
    end_command(&mut cur, out);
    strip_keywords(out);
}

/// Ends the word being read: a redirection's target marks the command as
/// writing, anything else is one of its words.
fn end_word(w: &mut Word, cur: &mut Simple, redirect: &mut Option<bool>) {
    // `[` and `[[` alone are the test command, not a glob.
    if w.text == "["
        || w.text == "[["
        || w.text == "]"
        || w.text == "]]"
        || w.text == "{"
        || w.text == "}"
    {
        w.dynamic = false;
    }
    if w.started {
        match redirect.take() {
            Some(writes) => {
                if writes && (w.text != "/dev/null" || w.dynamic) && !w.text.starts_with('&') {
                    cur.writes = true;
                }
            }
            None => {
                cur.words.push(std::mem::take(&mut w.text));
                cur.dynamic.push(w.dynamic);
            }
        }
        *w = Word::default();
    }
}

fn end_command(cur: &mut Simple, out: &mut Parsed) {
    let c = std::mem::take(cur);
    if !c.words.is_empty() || c.writes {
        out.commands.push(c);
    }
}

/// Shell grammar words are not commands: `if rm x; then …` runs `rm x`.
fn strip_keywords(out: &mut Parsed) {
    for c in &mut out.commands {
        while c
            .words
            .first()
            .is_some_and(|w| KEYWORDS.contains(&w.as_str()))
        {
            c.words.remove(0);
            c.dynamic.remove(0);
        }
    }
    out.commands.retain(|c| !c.words.is_empty() || c.writes);
}

/// A `'…'` string from its opening quote at `i`; the index after it.
fn single_quoted(chars: &[char], i: usize, w: &mut Word, out: &mut Parsed) -> usize {
    w.started = true;
    match chars[i + 1..].iter().position(|x| *x == '\'') {
        Some(end) => {
            w.text.extend(&chars[i + 1..i + 1 + end]);
            i + end + 2
        }
        None => {
            out.opaque = true;
            w.text.extend(&chars[i + 1..]);
            chars.len()
        }
    }
}

/// A `"…"` string from just after its opening quote; the index after the
/// closing one. The substitutions inside are lexed as commands of their own.
fn double_quoted(
    chars: &[char],
    mut i: usize,
    w: &mut Word,
    out: &mut Parsed,
    depth: usize,
) -> usize {
    let mut closed = false;
    while i < chars.len() {
        match chars[i] {
            '"' => {
                closed = true;
                i += 1;
                break;
            }
            '\\' if matches!(chars.get(i + 1), Some('"' | '\\' | '$' | '`' | '\n')) => {
                w.text.push(chars[i + 1]);
                i += 2;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (inner, next) = balanced(chars, i + 2);
                lex(&inner, out, depth + 1);
                w.text.push_str("$(…)");
                w.dynamic = true;
                i = next;
            }
            '`' => {
                let end = chars[i + 1..]
                    .iter()
                    .position(|x| *x == '`')
                    .map(|e| i + 1 + e);
                let inner: String = chars[i + 1..end.unwrap_or(chars.len())].iter().collect();
                lex(&inner, out, depth + 1);
                // A command substitution, shown as the shell writes it: `…`.
                w.text.extend(['`', '…', '`']);
                w.dynamic = true;
                i = end.map_or(chars.len(), |e| e + 1);
            }
            '$' => {
                w.text.push('$');
                w.dynamic = true;
                i += 1;
            }
            ch => {
                w.text.push(ch);
                i += 1;
            }
        }
    }
    if !closed {
        out.opaque = true;
    }
    i
}

/// An unquoted `$(…)` or `<(…)`/`>(…)` at `i`, lexed as a command of its
/// own and standing in the word as `marker`; the index after it.
fn substitution(
    chars: &[char],
    i: usize,
    marker: &str,
    w: &mut Word,
    out: &mut Parsed,
    depth: usize,
) -> usize {
    let (inner, next) = balanced(chars, i + 2);
    lex(&inner, out, depth + 1);
    w.text.push_str(marker);
    w.started = true;
    w.dynamic = true;
    next
}

/// A redirection operator at `i`; the index after it. Unless it names a
/// descriptor (`>&2`), the next word is its target.
fn redirection(
    chars: &[char],
    mut i: usize,
    w: &mut Word,
    cur: &mut Simple,
    redirect: &mut Option<bool>,
) -> usize {
    let c = chars[i];
    // A file descriptor written straight before it (`2>`) is part
    // of the redirection, not a word.
    if w.started && !w.text.is_empty() && !w.dynamic && w.text.chars().all(|d| d.is_ascii_digit()) {
        *w = Word::default();
    } else {
        end_word(w, cur, redirect);
    }
    // `>`, `>>`, `>|` and `<>` (opened read-write) write; `<`,
    // `<<` and `<<<` read.
    let writes = c == '>' || chars.get(i + 1) == Some(&'>');
    i += 1;
    while i < chars.len() && matches!(chars[i], '>' | '<' | '|') {
        i += 1;
    }
    if chars.get(i) == Some(&'&') {
        // `>&2`: a descriptor, not a file.
        i += 1;
        let fd_end = chars[i..]
            .iter()
            .position(|x| !x.is_ascii_digit() && *x != '-')
            .map_or(chars.len(), |e| i + e);
        if fd_end > i {
            return fd_end;
        }
    }
    *redirect = Some(writes);
    i
}

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "!", "{", "}", "case",
    "esac", "in",
];

/// The text up to the `)` that closes one opened just before `from`, and
/// the index after it; quotes inside are respected.
fn balanced(chars: &[char], from: usize) -> (String, usize) {
    let mut depth = 1;
    let mut i = from;
    let mut quote: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) if c == '\\' => i += 1,
            Some(_) => {}
            None => match c {
                '\'' | '"' => quote = Some(c),
                '\\' => i += 1,
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return (chars[from..i].iter().collect(), i + 1);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    (chars[from.min(chars.len())..].iter().collect(), chars.len())
}

/// Programs that run another program named by their arguments, with the
/// options of theirs that take a value.
const WRAPPERS: &[(&str, &[&str])] = &[
    (
        "sudo",
        &["-u", "-g", "-h", "-p", "-C", "-D", "-R", "-T", "-U"],
    ),
    ("doas", &["-u", "-C"]),
    ("command", &[]),
    ("builtin", &[]),
    ("exec", &["-a"]),
    ("nohup", &[]),
    ("nice", &["-n"]),
    ("ionice", &["-c", "-n", "-p"]),
    ("time", &["-f", "-o"]),
    ("env", &["-u", "-C", "-S"]),
    (
        "xargs",
        &[
            "-I",
            "-i",
            "-n",
            "-P",
            "-L",
            "-l",
            "-d",
            "-E",
            "-e",
            "-s",
            "-a",
            "--max-args",
            "--max-procs",
            "--delimiter",
            "--replace",
            "--arg-file",
        ],
    ),
    ("timeout", &["-s", "-k", "--signal", "--kill-after"]),
    ("stdbuf", &["-i", "-o", "-e"]),
    ("unbuffer", &[]),
    ("setsid", &[]),
    ("chronic", &[]),
    ("busybox", &[]),
    ("watch", &["-n", "-d"]),
];

/// Shells, which run a command line given to them.
pub(crate) const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish", "ash"];

pub(crate) fn basename(w: &str) -> &str {
    w.rsplit('/').next().unwrap_or(w)
}

/// Every form a deny rule is matched against: the command as written, then
/// with what only wraps a program stripped, and the commands a shell,
/// `eval` or `find -exec` would run from its arguments. Each word comes with
/// whether the shell still expands it. Returns true when some form's
/// program is a word the shell computes — or a nested command line is — so
/// what runs cannot be known from the text.
fn deny_forms(words: &[(String, bool)], out: &mut Vec<Vec<String>>, depth: usize) -> bool {
    if words.is_empty() {
        return false;
    }
    if depth > MAX_NESTING {
        return true;
    }
    let texts = |w: &[(String, bool)]| w.iter().map(|(t, _)| t.clone()).collect::<Vec<String>>();
    out.push(texts(words));
    let mut unknown = false;
    let mut w: Vec<(String, bool)> = words.to_vec();
    loop {
        // `FOO=bar cmd`
        while w.first().is_some_and(|(x, _)| {
            x.contains('=')
                && !x.starts_with('=')
                && x.split('=')
                    .next()
                    .is_some_and(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        }) {
            w.remove(0);
        }
        let Some((first, dynamic)) = w.first().cloned() else {
            return unknown;
        };
        if dynamic {
            return true;
        }
        let prog = basename(&first).to_string();
        if prog != first {
            w[0].0 = prog.clone();
        }
        let Some((_, takes)) = WRAPPERS.iter().find(|(n, _)| *n == prog) else {
            break;
        };
        w.remove(0);
        // Its options, and a value after each that takes one.
        while let Some((o, _)) = w.first().cloned() {
            if prog == "env" && o.contains('=') {
                w.remove(0);
                continue;
            }
            if !o.starts_with('-') || o == "-" {
                break;
            }
            w.remove(0);
            if o == "--" {
                break;
            }
            if takes.contains(&o.as_str()) && !w.is_empty() {
                w.remove(0);
            }
        }
        // `timeout 5 cmd`: its duration.
        if prog == "timeout"
            && w.first()
                .is_some_and(|(d, _)| d.chars().next().is_some_and(|c| c.is_ascii_digit()))
        {
            w.remove(0);
        }
        if prog == "nice"
            && w.first()
                .is_some_and(|(d, _)| d.starts_with('-') || d.parse::<i32>().is_ok())
        {
            w.remove(0);
        }
        if w.is_empty() {
            return unknown;
        }
        out.push(texts(&w));
    }
    out.push(texts(&w));
    let prog = w[0].0.clone();
    // `bash -c 'rm x'`, `eval 'rm x'`: the string is a command line.
    let nested: Option<(String, bool)> = if SHELLS.contains(&prog.as_str()) {
        w.iter()
            .position(|(a, _)| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))
            .and_then(|i| w.get(i + 1))
            .cloned()
    } else if prog == "eval" {
        Some((texts(&w[1..]).join(" "), w[1..].iter().any(|(_, d)| *d)))
    } else {
        None
    };
    if let Some((line, dynamic)) = nested {
        let inner = split(&line);
        unknown |= dynamic || inner.opaque;
        for c in inner.commands {
            unknown |= deny_forms(&pairs(&c), out, depth + 1);
        }
    }
    // `find . -exec rm {} \;`
    if prog == "find" {
        let mut i = 0;
        while i < w.len() {
            if matches!(w[i].0.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                let end = w[i + 1..]
                    .iter()
                    .position(|(a, _)| a == ";" || a == "+")
                    .map_or(w.len(), |e| i + 1 + e);
                unknown |= deny_forms(&w[i + 1..end], out, depth + 1);
                i = end;
            }
            i += 1;
        }
        if w.iter().any(|(a, _)| a == "-delete") {
            out.push(vec!["rm".into()]);
        }
    }
    unknown
}
