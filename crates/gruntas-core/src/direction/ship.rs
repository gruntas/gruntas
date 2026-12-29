//! Shipping a session's PR from the chat, as words and buttons (OC12). Pure:
//! what gruntas does with them is the harness's (`sync::ship`).
//!
//! - **"Ship it"** ([`asks`]): a message that is nothing but the request to
//!   merge a PR, by its form: "ship it", "ok, merge the PR", "land #42 when
//!   the checks pass", "ship the login test PR". One word more ("ship the new
//!   header", "ship it and start on the footer") and it is not this: it is
//!   work, and goes where any sentence goes.
//! - **"It's not done"** ([`about_delivery`]): a message that says or asks
//!   only where the delivery is, every word of it one such a message is made
//!   of: "nothing was released", "why isn't it merged?". With anything else
//!   in it, it may be work, and is not this.
//!
//! Neither merges anything: whoever holds the bot's token can type both.
//! They ask, and the approval is Face ID's (`sync::ship`).

/// The prefix of every reference a ship message's button carries.
pub const PREFIX: &str = "ship:";

/// What a chat-started session is told, by gruntas and not by the person:
/// what it can't do, and who does it.
pub const TOLD: &str = "gruntas started this session from the person's chat. You cannot merge, release or deploy from here, and you do not need to: when your turn ends, gruntas pushes your branch and opens or updates its pull request, and gruntas merges, releases and deploys, only with the person's approval. Do not prepare a release, write a release commit or bump a version unless the task itself asks for that. A message saying that something is not merged, released or deployed yet is not a request for work: say that the pull request waits for the person's approval, and change nothing.";

/// What a ship message's button does when pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// `[Ship]`: ask to ship the message's PR.
    Ship,
    /// One of the PRs a "Which one?" offers, by its place among them.
    Pick(u8),
    /// `[Send to the session]`: what failed, as a message to the session.
    Fix,
}

impl Press {
    /// The reference its button carries, within the chat's `MAX_REFERENCE`.
    pub fn reference(self) -> String {
        match self {
            Press::Ship => format!("{PREFIX}ask"),
            Press::Pick(i) => format!("{PREFIX}pick:{i}"),
            Press::Fix => format!("{PREFIX}fix"),
        }
    }

    /// The press a reference names; none for one that is not a ship
    /// message's.
    pub fn parse(reference: &str) -> Option<Press> {
        Some(match reference.strip_prefix(PREFIX)? {
            "ask" => Press::Ship,
            "fix" => Press::Fix,
            other => Press::Pick(other.strip_prefix("pick:")?.parse().ok().filter(|i| usize::from(*i) < crate::chat::MAX_BUTTONS)?),
        })
    }
}

/// Where a PR gruntas opened stands, as every screen says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    Ready,
    Shipping,
    Merged,
}

impl Stands {
    pub fn words(self) -> &'static str {
        match self {
            Stands::Ready => "PR ready",
            Stands::Shipping => "Shipping",
            Stands::Merged => "Merged",
        }
    }
}

/// Which PR a request to ship names; nothing named is the one in question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Which {
    pub number: Option<u64>,
    /// Words of its session's title or project.
    pub words: Vec<String>,
}

/// Words before the request that change nothing of it.
const BEFORE: [&str; 54] = [
    "ok", "okay", "k", "yes", "yep", "yeah", "yup", "sure", "great", "good", "nice", "perfect", "cool", "awesome", "fine", "alright", "all", "right", "looks", "look", "to", "me", "lgtm", "approved", "work", "job", "thanks", "thank", "thx", "hey", "hi", "gruntas",
    "please", "pls", "plz", "now", "then", "so", "and", "just", "go", "ahead", "let", "lets", "us", "can", "could", "would", "will", "you", "we", "i", "want", "do",
];
/// Words after it that change nothing of it.
const AFTER: [&str; 20] = ["now", "please", "pls", "plz", "thanks", "thank", "you", "thx", "ty", "then", "already", "today", "asap", "again", "for", "me", "ok", "okay", "yes", "gruntas"];
/// What follows "when", "once", "if" or "after" for the whole to be "when it
/// can be merged", which it waits for anyway.
const WHEN: [&str; 21] = ["it", "its", "is", "are", "the", "all", "everything", "check", "checks", "ci", "test", "tests", "build", "pass", "passes", "passed", "green", "ready", "done", "youre", "finished"];
/// What "ship" is said of, naming no PR.
const IT: [&str; 5] = ["it", "this", "that", "them", "these"];
/// What a PR is said to be.
const DETERMINER: [&str; 6] = ["the", "this", "that", "my", "our", "your"];
/// Words that say a phrase before "PR" is more than a name ("a fix for the
/// PR", "main into the PR").
const NOT_A_NAME: [&str; 22] = ["into", "to", "from", "with", "in", "on", "for", "of", "and", "then", "or", "but", "by", "as", "a", "an", "not", "it", "at", "after", "before", "without"];

/// `text`'s words: lower case, apostrophes dropped ("isn't" is "isnt"),
/// split at anything else that is no letter or digit, a `#` kept as the
/// start of its number.
fn words(text: &str) -> Vec<String> {
    let text = text.to_lowercase().replace(['\'', '\u{2019}'], "").replace('#', " #");
    text.split(|c: char| !c.is_alphanumeric() && c != '#').filter(|w| !w.is_empty() && *w != "#").map(String::from).collect()
}

fn number(word: &str) -> Option<u64> {
    word.strip_prefix('#').unwrap_or(word).parse().ok()
}

/// `text` as a request to ship a PR; none when it is anything else, or
/// anything more.
pub fn asks(text: &str) -> Option<Which> {
    let all = words(text);
    let mut t: Vec<&str> = all.iter().map(String::as_str).collect();
    while t.first().is_some_and(|w| BEFORE.contains(w)) {
        t.remove(0);
    }
    if let Some(i) = t.iter().position(|w| ["when", "once", "if", "after"].contains(w)).filter(|i| *i > 0)
        && t.len() > i + 1
        && t[i + 1..].iter().all(|w| WHEN.contains(w))
    {
        t.truncate(i);
    }
    while t.last().is_some_and(|w| AFTER.contains(w)) {
        t.pop();
    }
    let object = match t.as_slice() {
        ["shipit"] => &[],
        ["squash", "and", "merge", rest @ ..] | ["ship" | "merge" | "land", rest @ ..] => rest,
        ["get" | "have", rest @ .., "merged" | "shipped" | "landed"] if !rest.is_empty() => rest,
        _ => return None,
    };
    which(on_target(object))
}

/// `text`, the answer to "Which one?", as the PR it names: "42", "the login
/// test one", "login test".
pub fn picks(text: &str) -> Option<Which> {
    if let Some(n) = number(text.trim()) {
        return Some(Which { number: Some(n), words: Vec::new() });
    }
    [text, &format!("ship {text}"), &format!("ship {text} pr")].into_iter().find_map(|t| asks(t).filter(Which::names))
}

/// `t` less where it goes ("to main", "into production"), or its "in".
fn on_target<'a, 'w>(t: &'a [&'w str]) -> &'a [&'w str] {
    let place = |w: &str| ["main", "master", "trunk", "production", "prod", "live"].contains(&w);
    match t {
        [before @ .., "to" | "into" | "in" | "on", p] if place(p) => before,
        [before @ .., "to" | "into" | "in" | "on", "the", p] if place(p) => before,
        [before @ .., "in"] => before,
        t => t,
    }
}

/// Which PR `t` says; none when it is not a PR that it says.
fn which(t: &[&str]) -> Option<Which> {
    let is_pr = |t: &[&str]| matches!(t, ["pr" | "prs"] | ["pull", "request" | "requests"]);
    let nothing = Some(Which::default());
    match t {
        [] => return nothing,
        [w] if IT.contains(w) => return nothing,
        [n] if n.starts_with('#') => return number(n).map(|n| Which { number: Some(n), words: Vec::new() }),
        _ => {}
    }
    let t = if DETERMINER.contains(&t[0]) { &t[1..] } else { t };
    if is_pr(t) || matches!(t, ["change" | "changes" | "branch"]) {
        return nothing;
    }
    if let Some((n, pr)) = t.split_last()
        && let Some(n) = number(n).filter(|_| is_pr(pr))
    {
        return Some(Which { number: Some(n), words: Vec::new() });
    }
    // "the login test PR", "the login one".
    let name = match t {
        [name @ .., "pr" | "one"] => name,
        [name @ .., "pull", "request"] => name,
        _ => return None,
    };
    let named = !name.is_empty() && name.len() <= 8 && !name.iter().any(|w| NOT_A_NAME.contains(w));
    named.then(|| Which { number: None, words: name.iter().map(|w| w.to_string()).collect() })
}

impl Which {
    /// Whether it says which PR at all.
    pub fn names(&self) -> bool {
        self.number.is_some() || !self.words.is_empty()
    }

    /// Whether the PR `number` of the session `title` in `project` is one it
    /// says.
    pub fn is(&self, number: Option<u64>, title: &str, project: &str) -> bool {
        let of = words(&format!("{title} {project}"));
        self.number.is_none_or(|n| number == Some(n)) && self.words.iter().all(|w| of.contains(w))
    }
}

/// What a message about delivery is made of, beside what follows.
const CLOSED: [&str; 72] = [
    "it", "its", "this", "that", "thats", "is", "isnt", "was", "wasnt", "are", "arent", "has", "hasnt", "have", "havent", "had", "been", "be", "being", "did", "didnt", "does", "doesnt", "will", "wont", "not", "no", "nope", "none", "nothing", "never", "why", "when", "how", "come",
    "where", "what", "about", "still", "yet", "even", "actually", "really", "already", "now", "but", "and", "or", "so", "the", "a", "my", "our", "there", "theres", "you", "we", "i", "see", "say", "says", "said", "to", "main", "master", "production", "prod", "hey", "ok", "got", "get", "though",
];
/// Words that say a delivery happened, or did not.
const DELIVERED: [&str; 9] = ["merged", "released", "shipped", "deployed", "landed", "published", "live", "unmerged", "unreleased"];
/// Words of delivery that could be work to do ("release it"): only beside a
/// question or a no.
const DELIVERY: [&str; 8] = ["merge", "release", "ship", "deploy", "land", "released", "pr", "version"];
const DONE: [&str; 5] = ["done", "finished", "complete", "completed", "over"];
const NO: [&str; 13] = ["not", "no", "none", "nothing", "never", "isnt", "wasnt", "arent", "hasnt", "havent", "didnt", "doesnt", "wont"];
const ASKS: [&str; 8] = ["why", "when", "how", "where", "what", "did", "does", "has"];

/// Whether `text` only says, or asks, where the delivery of the work is:
/// that it is not done, merged, released or deployed, or why, or when. Every
/// word of it is one such a message is made of, so none asks for work.
pub fn about_delivery(text: &str) -> bool {
    let all = words(text);
    let has = |of: &[&str]| all.iter().any(|w| of.contains(&w.as_str()));
    let known = |w: &String| [&CLOSED[..], &DELIVERED, &DELIVERY, &DONE, &["pull", "request"]].iter().any(|of| of.contains(&w.as_str()));
    let says = has(&DELIVERED) || (has(&NO) && (has(&DONE) || has(&DELIVERY))) || (has(&ASKS) && has(&DELIVERY));
    all.len() <= 24 && says && all.iter().all(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OC12: the ways to say "ship it", and which PR each says.
    #[test]
    fn oc12_ship_it_and_its_variants_ask_to_ship() {
        for t in [
            "ship it", "Ship it!", "SHIP IT 🚀", "shipit", "ship", "merge", "merge it", "land it", "ok ship it", "Looks good. Ship it!", "lgtm, merge it", "yes, merge this please", "go ahead and merge", "can you merge it?", "please merge the PR", "merge the pull request",
            "merge it to main", "merge it in", "ship it when the checks pass", "merge it once it's green", "squash and merge it", "get it merged", "let's ship it", "ship it now, thanks", "ship the changes", "I want to ship it", "land this", "merge that PR",
        ] {
            assert_eq!(asks(t), Some(Which::default()), "{t}");
        }
        for (t, n) in [("merge #42", 42), ("ship PR 42", 42), ("ship PR #42 please", 42), ("merge the pull request 7", 7), ("land pr#9", 9)] {
            assert_eq!(asks(t), Some(Which { number: Some(n), words: vec![] }), "{t}");
        }
        for (t, w) in [("ship the login test PR", "login test"), ("merge the checkout one", "checkout"), ("ship the header pull request", "header")] {
            assert_eq!(asks(t).map(|w| w.words.join(" ")).as_deref(), Some(w), "{t}");
        }
        let login = asks("ship the login test PR").unwrap();
        assert!(login.is(Some(42), "Fix the login test", "gruntas") && !login.is(Some(42), "Checkout totals", "gruntas"));
        assert!(!asks("ship #41").unwrap().is(Some(42), "Fix the login test", "gruntas"));
    }

    /// OC12: "Which one?" takes a number or a name, however it is said.
    #[test]
    fn oc12_which_one_takes_a_number_or_a_name() {
        for t in ["42", "#42", " 42 ", "ship #42", "PR 42"] {
            assert_eq!(picks(t), Some(Which { number: Some(42), words: vec![] }), "{t}");
        }
        for t in ["the login test one", "The login test one.", "login test", "the login test", "the login test PR", "ship the login test one"] {
            assert_eq!(picks(t).map(|w| w.words.join(" ")).as_deref(), Some("login test"), "{t}");
        }
        for t in ["", "it"] {
            assert_eq!(picks(t), None, "{t}");
        }
    }

    /// OC12: work that only uses the word stays work, as does a request with
    /// more in it, and a no.
    #[test]
    fn oc12_work_that_only_uses_the_word_is_not_a_request_to_ship() {
        for t in [
            "ship the new header", "merge the two login forms", "merge main into the PR", "land the plane animation", "ship it and start on the footer", "ship a fix for the PR", "don't ship it", "do not merge it yet", "not yet, merge it later", "should we ship it?", "why did you merge it?",
            "fix the merge conflict", "ship the header with a new logo", "merge the header and footer into one", "add a ship it button", "landing page", "is it merged?", "", "yes", "looks good", "get it working", "ship it to the archive table",
        ] {
            assert_eq!(asks(t), None, "{t}");
        }
    }

    /// OC12: a message about delivery is known by every word of it, and work
    /// to do is never one.
    #[test]
    fn oc12_a_message_about_delivery_is_no_request_for_work() {
        for t in [
            "it's not done", "It's not done. Nothing was released", "nothing was released", "why isn't it merged?", "it isn’t merged", "is it merged?", "still not merged", "not released yet", "when will it be deployed?", "has it shipped?", "did you merge it?", "you didn't merge it",
            "where is the PR?", "there's no release", "why did nothing get released", "it's not live", "when does it ship?", "that's not finished yet",
        ] {
            assert!(about_delivery(t), "{t}");
        }
        for t in [
            "it's not done, the footer is missing", "release it", "deploy it", "ship it", "make a release", "it's not working", "is it done?", "it's done", "", "nothing", "merge the header and the footer", "the release notes are not done", "why is the login test failing?", "it's not merged because the lint fails, fix it", "add a version", "what about the footer",
            "bump the version",
        ] {
            assert!(!about_delivery(t), "{t}");
        }
    }

    /// A ship message's buttons are its own: no route line's, no chat press.
    #[test]
    fn oc12_a_press_reads_back_and_is_nobody_elses() {
        for p in [Press::Ship, Press::Pick(0), Press::Pick(7), Press::Fix] {
            let r = p.reference();
            assert!(crate::chat::reference_shaped(&r));
            assert_eq!(Press::parse(&r), Some(p));
            assert_eq!((crate::chat::Press::parse(&r), super::super::telegram::Tap::parse(&r)), (None, None));
        }
        for r in ["ship:pick:8", "ship:", "ship:merge", "ask", "dir:ship"] {
            assert_eq!(Press::parse(r), None, "{r}");
        }
    }

    /// OC12: what a chat-started session is told says it can't deliver, who
    /// does, and to leave releases alone.
    #[test]
    fn oc12_the_session_is_told_who_delivers() {
        for say in ["cannot merge, release or deploy", "only with the person's approval", "bump a version unless the task itself asks", "not a request for work"] {
            assert!(TOLD.contains(say), "{say}");
        }
    }
}
