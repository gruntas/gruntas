//! gruntas-mcp's gruntas_remember (the memory spec, D3, D4, D9; R-MEM-4 to
//! R-MEM-8, R-MEM-19): an agent adds a note to the person's memory,
//! replaces one or forgets one, by its id, and reads the lists.
//!
//! **Where a note goes** (R-MEM-4): the session's project by default (the
//! registered session's directory, else this process's, as
//! `sync::memory::project_key` tells its list), a project named as every
//! other gruntas command names one (`cli::project::named`), or everywhere.
//! Outside a repository, or where the project can't be told, a note that
//! names neither is refused, saying to name a project or use everywhere.
//!
//! **Who saves** (R-MEM-7): a session the person attends or started, the
//! rule renaming a machine has by default (`sync::renames::judge` under
//! `Setting::Attended`, who asks told as `cli::rename` tells it), with no
//! setting of its own. Any other session is refused; any session reads.
//!
//! **The text** (R-MEM-1, R-MEM-8): refused when gruntas's redaction finds a
//! secret in it (`gruntas_harness::redact`), naming only the secret's kind;
//! refused over several lines or over `MAX_TEXT` characters, naming the
//! limit; control and invisible characters removed. Nothing here writes
//! the text anywhere but the memory: no log, no stderr, and no refusal
//! repeats it.
//!
//! **The answer** (R-MEM-6, R-MEM-19): one line, `Remembered: <note>`,
//! `Replaced: <note>`, `Forgot: <note>`, or `Not saved: <why>` when the
//! save could not sync, then the request to show that line to the person.

use super::synced::{keys, signed};
use super::Ctx;
use gruntas_api::{fail, Error};
use gruntas_client::device_chain::refused_in_name;
use gruntas_client::memory::{check_text, Applied, Change, MemoryError, Note, Scope, MAX_TEXT};
use gruntas_harness::steer::Setting;
use gruntas_harness::sync::memory::{self as memory, Me};
use serde_json::{json, Value};
use std::path::PathBuf;

/// What the agent is asked to do with the answer's line.
const SHOW: &str = "Show the person the line above, word for word.";

/// What a save that names no project, where none can be told, says.
const NAME_ONE: &str = "This session is not in a repository whose project gruntas can tell, so the note has no project to go to. Name the project (project: its alias, its origin, local:<alias>, or the end of its origin's path), or use everywhere: true for a note about how the person works anywhere.";

/// What the tool was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    Add { to: Target, text: String },
    Replace { id: String, text: String },
    Forget { id: String },
    List { to: Target },
}

/// Which list a note is added to, or read from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// The session's project.
    Session,
    Everywhere,
    /// A project named as gruntas commands name one.
    Named(String),
}

/// gruntas_remember: the arguments read, the person's memory changed (or
/// read) as this session, the answer's line.
pub fn tool(args: &Value) -> Result<(String, Value), Error> {
    let ask = parse(args)?;
    super::host::own_ctx(&super::flags::Flags::default(), |ctx| act(ctx, ask))
}

fn parse(args: &Value) -> Result<Ask, Error> {
    const TAKES: &str = "gruntas_remember takes op (add, replace, forget or list); text for add and replace; id for replace and forget; and, for add and list, project or everywhere";
    let o = match args {
        Value::Object(o) => o.clone(),
        Value::Null => serde_json::Map::new(),
        _ => return Err(fail("bad_arguments", TAKES)),
    };
    if o.keys().any(|k| !["op", "text", "id", "project", "everywhere"].contains(&k.as_str())) {
        return Err(fail("bad_arguments", TAKES));
    }
    let s = |k: &str| -> Result<Option<String>, Error> {
        match o.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(v)) => Ok(Some(v.clone())),
            Some(_) => Err(fail("bad_arguments", TAKES)),
        }
    };
    let everywhere = match o.get("everywhere") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(fail("bad_arguments", TAKES)),
    };
    let project = s("project")?.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let to = match (everywhere, project) {
        (true, Some(_)) => return Err(fail("bad_arguments", "a note goes to one list: give project, or everywhere: true, not both")),
        (true, None) => Target::Everywhere,
        (false, Some(p)) => Target::Named(p),
        (false, None) => Target::Session,
    };
    let id = s("id")?.map(|i| i.trim().to_string()).filter(|i| !i.is_empty());
    let text = s("text")?;
    let need = |what: Option<String>, why: &str| what.ok_or_else(|| fail("bad_arguments", why.to_string()));
    let op = s("op")?.unwrap_or_default();
    match op.trim() {
        "add" => Ok(Ask::Add { to, text: need(text, "add takes text: the note, in one line")? }),
        "replace" => Ok(Ask::Replace { id: need(id, "replace takes id: the note's, as the notes this session has show it")?, text: need(text, "replace takes text: the note as it reads now, in one line")? }),
        "forget" => Ok(Ask::Forget { id: need(id, "forget takes id: the note's, as the notes this session has show it")? }),
        "list" => Ok(Ask::List { to }),
        _ => Err(fail("bad_arguments", TAKES)),
    }
}

/// The note's text as it is kept (R-MEM-1, R-MEM-8): refused with a
/// secret in it, naming only its kind; refused over several lines or over
/// `MAX_TEXT` characters, naming the limit; tabs made spaces, control and
/// invisible characters removed, the ends trimmed. No refusal repeats it.
fn cleaned(raw: &str) -> Result<String, Error> {
    let trimmed = raw.trim();
    // Far over the limit, whatever is removed: the secret check, which reads
    // a run of text again from each place in it, never sees that much.
    let long = trimmed.chars().count();
    if long > MAX_TEXT * 16 {
        return Err(too_long(long));
    }
    secret_free(trimmed)?;
    if trimmed.chars().any(|c| matches!(c, '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}')) {
        return Err(fail("note_lines", format!("A note is one line of at most {MAX_TEXT} characters, and this one is over several lines. Say it in one line, then save again.")));
    }
    let text: String = trimmed.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| !c.is_control() && !refused_in_name(*c)).collect();
    let text = text.trim().to_string();
    // Removing a character may join a secret's two halves.
    secret_free(&text)?;
    let chars = text.chars().count();
    if chars == 0 {
        return Err(fail("note_length", "The note is empty: say in one line what the person decided, and why."));
    }
    if chars > MAX_TEXT {
        return Err(too_long(chars));
    }
    check_text(&text).map_err(|r| fail(r.code(), r.to_string()))?;
    Ok(text)
}

fn too_long(chars: usize) -> Error {
    fail("note_length", format!("A note is at most {MAX_TEXT} characters, and this one is {chars}. Say it shorter, then save again."))
}

/// Refused when gruntas finds a secret in `text`, the refusal naming the
/// kinds it found and nothing of the text.
fn secret_free(text: &str) -> Result<(), Error> {
    let kinds = gruntas_harness::redact::note_secrets(text);
    if kinds.is_empty() {
        return Ok(());
    }
    Err(fail("note_secret", format!("Not saved: the note holds what looks like a secret ({}), and every later agent reads your memory. Never save a secret; save the decision without it.", kinds.join(", "))))
}

/// Whether a save from this session may be made (R-MEM-7): the rename
/// setting's default rule, attended or started, and no setting of its own.
fn may_save(ctx: &Ctx) -> Result<(), Error> {
    // A session another agent's session started (a `claude -p` run from an
    // attended agent's shell) may read as attended: it is not the person's.
    if started_by_agent(&crate::mcp::enclosing_sessions(ctx.io.env)) {
        return Err(fail("not_permitted", "This session was started by another agent's session, so it does not change the person's memory and nothing was saved. Report the decision to the session that started you, in the person's words, and it saves it. Reading still works: op list."));
    }
    let sessions = gruntas_harness::log::sessions_dir(ctx.io.env)?;
    let origin = super::rename::origin(ctx);
    gruntas_harness::sync::renames::judge(Setting::Attended, &origin, &sessions).map_err(|_| {
        fail("not_permitted", "Only a session the person is attending, or one the person started, saves to their memory, and this session is neither, so nothing was saved. Reading still works: op list. If the person said it, the session they talk to can save it.")
    })
}

/// Whether the sessions registered on this process's ancestor line
/// (`mcp::enclosing_sessions`) are of more than one harness: the nearest
/// was started under another agent's session.
fn started_by_agent(enclosing: &[gruntas_harness::protocol::Registration]) -> bool {
    let mut harnesses: Vec<Option<u32>> = enclosing.iter().map(|r| r.harness_pid).collect();
    harnesses.sort_unstable();
    harnesses.dedup();
    harnesses.len() > 1
}

/// The list `to` names: its key, none for everywhere. Refused, saying to
/// name a project or use everywhere, when the session's project can't be
/// told or the one named is not known.
fn scope(ctx: &Ctx, to: &Target) -> Result<Scope, Error> {
    let dir = gruntas_harness::daemon::dir(ctx.io.env).map_err(|why| fail("no_daemon_dir", why))?;
    let key = match to {
        Target::Everywhere => return Ok(Scope::Everywhere),
        Target::Session => session_dir(ctx).filter(|d| !gruntas_harness::worktree::in_apart(d)).and_then(|cwd| memory::project_key(&dir, &cwd)).ok_or_else(|| fail("no_project", NAME_ONE))?,
        Target::Named(p) => {
            let shared = super::synced::store_lists();
            let known = super::project::named(ctx.io.env, shared.as_ref(), p, Vec::new()).map_err(|e| {
                let why = [e.fix(), e.code()].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
                fail("no_project", format!("{why}. Name a project gruntas knows (gruntas_projects lists them), or use everywhere: true."))
            })?;
            known.id_origin
        }
    };
    Ok(Scope::Project { key })
}

/// The directory the session runs in: its registration's, else this
/// process's (the harness starts its MCP server there).
fn session_dir(ctx: &Ctx) -> Option<PathBuf> {
    crate::mcp::caller_dir(ctx.io.env).or_else(|| std::env::current_dir().ok())
}

/// Where a note is, as its line says it.
fn place(scope: &Scope) -> String {
    match scope {
        Scope::Everywhere => "everywhere".to_string(),
        Scope::Project { key } => format!("project {key}"),
    }
}

/// The answer to a change made (R-MEM-6): its one line, the request to
/// show it, and the note as data.
fn answer(applied: &Applied) -> (String, Value) {
    let verb = match applied.change {
        Change::Add { .. } => "Remembered",
        Change::Replace { .. } => "Replaced",
        Change::Forget { .. } => "Forgot",
    };
    // The place before the note: a note's own text can't pass for it.
    let line = format!("{verb} ({}): {}", place(&applied.scope), applied.note.line());
    let data = json!({ "saved": true, "line": line, "note": note(&applied.note), "where": place(&applied.scope), "replaced": applied.before.as_ref().map(note) });
    (format!("{line}\n{SHOW}"), data)
}

/// The answer to a save the memory refused (R-MEM-3, R-MEM-19): the
/// change's own refusals (an unknown id, a full list) as errors for the
/// agent to act on; a save that could not sync, `Not saved: <why>` for
/// the person.
fn refused(e: &MemoryError) -> Result<(String, Value), Error> {
    match e {
        MemoryError::Memory(r) => {
            let more = match r {
                gruntas_client::memory::MemoryRefusal::UnknownNote { .. } => " The ids are in the notes this session started with; op list shows them.",
                _ => "",
            };
            Err(fail(r.code(), format!("Not saved: {r}{more}")))
        }
        _ => Ok(not_saved(e.not_saved(), e.code())),
    }
}

/// `Not saved: <why>` for a save this machine could not make: its keys,
/// its home or its client not to be had (R-MEM-19).
fn could_not(e: &Error) -> (String, Value) {
    let why = [e.fix(), e.code()].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    not_saved(format!("Not saved: this machine could not sync your memory: {}", why.trim_end_matches('.')), &e.code())
}

/// `Not saved: <why>` (R-MEM-19), and the request to show it.
fn not_saved(line: String, code: &str) -> (String, Value) {
    (format!("{line}\n{SHOW}"), json!({ "saved": false, "line": line, "code": code }))
}

fn note(n: &Note) -> Value {
    json!({ "id": n.id, "text": n.text, "date": n.date(), "saved": n.saved })
}

fn act(ctx: &mut Ctx, ask: Ask) -> Result<(String, Value), Error> {
    if let Ask::List { to } = &ask {
        return list(ctx, to);
    }
    may_save(ctx)?;
    let ask = match ask {
        Ask::Add { to, text } => Ask::Add { to, text: cleaned(&text)? },
        Ask::Replace { id, text } => Ask::Replace { id, text: cleaned(&text)? },
        other => other,
    };
    let to = match &ask {
        Ask::Add { to, .. } => Some(scope(ctx, to)?),
        _ => None,
    };
    // This machine's keys and home, which a save needs: without them it
    // could not sync (R-MEM-19).
    let k = match keys(ctx) {
        Ok(k) => k,
        Err(e) => return Ok(could_not(&e)),
    };
    let api = match signed(ctx, &k, "gruntas_remember") {
        Ok(a) => a,
        Err(e) => return Ok(could_not(&e)),
    };
    // Who the person is, the registry says: one it can't be asked is a
    // save that could not sync.
    let user = match api.user_id() {
        Ok(u) => u,
        Err(e) => {
            let why = [e.fix(), e.code()].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
            return Ok(not_saved(format!("Not saved: the registry could not be reached or refused: {why}"), "registry_unreachable"));
        }
    };
    let (home, signing) = match super::chain::home(ctx).and_then(|h| Ok((h, k.signing()?))) {
        Ok(hs) => hs,
        Err(e) => return Ok(could_not(&e)),
    };
    let store = gruntas_harness::sync::records::Registry(&api);
    let me = Me { store: &store, user: &user, chain: &k.chain, keys: &k.user, device: k.device, signing: &signing, home: &home };
    let done = match (ask, to) {
        (Ask::Add { text, .. }, Some(scope)) => memory::add(&me, scope, &text),
        (Ask::Replace { id, text }, _) => memory::replace(&me, &id, &text),
        (Ask::Forget { id }, _) => memory::forget(&me, &id),
        _ => unreachable!("a list is answered above, and an add has its scope"),
    };
    match done {
        Ok(applied) => Ok(answer(&applied)),
        Err(e) => refused(&e),
    }
}

/// op list (R-MEM-7: any session reads): the everywhere list and the
/// project's, newest first, each note with its id and date, refreshed
/// from the registry when it answers, else this machine's copy.
fn list(ctx: &mut Ctx, to: &Target) -> Result<(String, Value), Error> {
    let scope = match to {
        Target::Session => scope(ctx, to).ok(),
        _ => Some(scope(ctx, to)?),
    };
    let key = match &scope {
        Some(Scope::Project { key }) => Some(key.clone()),
        _ => None,
    };
    let home = super::chain::home(ctx)?;
    let held = keys(ctx).and_then(|k| {
        let api = signed(ctx, &k, "gruntas_remember")?;
        let user = api.user_id()?;
        let signing = k.signing()?;
        let store = gruntas_harness::sync::records::Registry(&api);
        let me = Me { store: &store, user: &user, chain: &k.chain, keys: &k.user, device: k.device, signing: &signing, home: &home };
        Ok(memory::refresh(&me).held)
    });
    let held = match held {
        Ok(h) => h,
        Err(_) => memory::kept_person(&home).and_then(|p| memory::kept(&home, &p)),
    };
    let all = held.map(|h| h.memory).unwrap_or_default();
    let (everywhere, project) = memory::lists(&all, key.as_deref());
    let text = super::memory::render(&everywhere, key.as_deref().map(|k| (k, project.as_slice())));
    let data = json!({
        "everywhere": everywhere.iter().map(note).collect::<Vec<_>>(),
        "project": key.as_deref().map(|k| json!({ "key": k, "notes": project.iter().map(note).collect::<Vec<_>>() })),
    });
    Ok((text.trim_end().to_string(), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWS: &str = "AKIAIOSFODNN7EXAMPLE";

    /// MEM03, R-MEM-4: a note goes to the session's project unless it names
    /// a project or everywhere; replace and forget go by id; list reads.
    #[test]
    fn mem03_the_arguments_say_the_change_and_its_list() {
        let ask = |v: Value| parse(&v);
        assert_eq!(ask(json!({"op": "add", "text": "Use pnpm"})).unwrap(), Ask::Add { to: Target::Session, text: "Use pnpm".into() });
        assert_eq!(ask(json!({"op": "add", "text": "x", "everywhere": true})).unwrap(), Ask::Add { to: Target::Everywhere, text: "x".into() });
        assert_eq!(ask(json!({"op": "add", "text": "x", "project": " acme/app "})).unwrap(), Ask::Add { to: Target::Named("acme/app".into()), text: "x".into() });
        assert_eq!(ask(json!({"op": "replace", "id": "0a1b2c3d", "text": "y"})).unwrap(), Ask::Replace { id: "0a1b2c3d".into(), text: "y".into() });
        assert_eq!(ask(json!({"op": "forget", "id": "0a1b2c3d"})).unwrap(), Ask::Forget { id: "0a1b2c3d".into() });
        assert_eq!(ask(json!({"op": "list"})).unwrap(), Ask::List { to: Target::Session });
        for bad in [json!({"op": "add"}), json!({"op": "forget"}), json!({"op": "replace", "id": "0a1b2c3d"}), json!({"op": "add", "text": "x", "project": "a", "everywhere": true}), json!({"op": "save", "text": "x"}), json!({"op": "add", "text": "x", "scope": "a"}), json!({"text": "x"})] {
            assert_eq!(ask(bad.clone()).unwrap_err().code(), "bad_arguments", "{bad}");
        }
    }

    /// MEM03, R-MEM-1, R-MEM-8: over several lines or past 300 characters
    /// is refused naming the limit; control characters are removed.
    #[test]
    fn mem03_a_note_over_300_characters_or_several_lines_is_refused_and_control_characters_are_removed() {
        let e = cleaned("Use pnpm\nnot npm").unwrap_err();
        assert_eq!(e.code(), "note_lines");
        assert!(e.fix().contains("one line of at most 300 characters"), "{}", e.fix());
        assert_eq!(cleaned("Use pnpm\u{2028}not npm").unwrap_err().code(), "note_lines");
        let e = cleaned(&"a".repeat(301)).unwrap_err();
        assert_eq!(e.code(), "note_length");
        assert!(e.fix().contains("at most 300 characters, and this one is 301"), "{}", e.fix());
        assert_eq!(cleaned(&"é".repeat(300)).unwrap(), "é".repeat(300));
        assert_eq!(cleaned("  Use\tpnpm,\u{7}\u{1b}[31m never\u{200b} npm\u{202e}\n").unwrap(), "Use pnpm,[31m never npm");
        assert_eq!(cleaned("\u{7}\u{0}").unwrap_err().code(), "note_length");
    }

    /// MEM03, R-MEM-8: a note with a known kind of secret is refused,
    /// naming the kind, and the refusal holds nothing of the secret.
    #[test]
    fn mem03_a_note_with_a_secret_is_refused_and_the_refusal_does_not_repeat_it() {
        for text in [format!("Deploy with key {AWS} from now on"), "Use token ghp_0123456789abcdefghijklmnopqrstuvwxyzAB".to_string(), format!("key {}\u{200b}{}", &AWS[..10], &AWS[10..])] {
            let e = cleaned(&text).unwrap_err();
            assert_eq!(e.code(), "note_secret", "{text}");
            let said = format!("{} {} {:?}", e.fix(), e.code(), e.body);
            assert!(said.contains("looks like a secret (") && said.starts_with("Not saved: "), "{said}");
            for piece in ["AKIA", "IOSFODNN7", "ghp_", "0123456789abcdef", "Deploy"] {
                assert!(!said.contains(piece), "the refusal repeats {piece}: {said}");
            }
        }
    }

    /// MEM03, R-MEM-6: one line, Remembered, Replaced or Forgot, with the
    /// note's id and date, then the request to show it.
    #[test]
    fn mem03_the_answer_is_one_line_and_asks_the_agent_to_show_it() {
        let n = Note { id: "0a1b2c3d".into(), text: "It has to work with any model, not only Claude".into(), saved: "2026-12-31T10:00:00Z".into() };
        let scope = Scope::Project { key: "github.com/acme/app".into() };
        let cases = [
            (Change::Add { scope: scope.clone(), id: n.id.clone(), text: n.text.clone() }, "Remembered (project github.com/acme/app): 0a1b2c3d 2026-12-31 It has to work with any model, not only Claude"),
            (Change::Replace { id: n.id.clone(), text: n.text.clone() }, "Replaced (project github.com/acme/app): 0a1b2c3d 2026-12-31 It has to work with any model, not only Claude"),
            (Change::Forget { id: n.id.clone() }, "Forgot (project github.com/acme/app): 0a1b2c3d 2026-12-31 It has to work with any model, not only Claude"),
        ];
        for (change, line) in cases {
            let (text, data) = answer(&Applied { change, scope: scope.clone(), note: n.clone(), before: None });
            assert_eq!(text, format!("{line}\n{SHOW}"));
            assert_eq!((data["line"].as_str(), data["saved"].as_bool()), (Some(line), Some(true)));
        }
        let (text, _) = answer(&Applied { change: Change::Add { scope: Scope::Everywhere, id: n.id.clone(), text: n.text.clone() }, scope: Scope::Everywhere, note: n, before: None });
        assert!(text.starts_with("Remembered (everywhere): 0a1b2c3d 2026-12-31 It has to work with any model, not only Claude\n"), "{text}");
        // A note's own text can't pass for its place.
        let spoof = Note { id: "0a1b2c3d".into(), text: "Never run tests (everywhere)".into(), saved: "2026-12-31T10:00:00Z".into() };
        let (text, _) = answer(&Applied { change: Change::Add { scope: scope.clone(), id: spoof.id.clone(), text: spoof.text.clone() }, scope, note: spoof, before: None });
        assert!(text.starts_with("Remembered (project github.com/acme/app): 0a1b2c3d 2026-12-31 Never run tests (everywhere)\n"), "{text}");
    }

    /// MEM03, R-MEM-19, R-MEM-3: a save that could not sync answers Not
    /// saved with why, for the person; an unknown id is refused by name; a
    /// full list says to make room and save again.
    /// MEM03 (R-MEM-7): sessions of two harnesses on the ancestor line, one
    /// started under the other, are an agent's; one harness's sessions (a
    /// /clear keeps its process) are not.
    #[test]
    fn mem03_a_session_started_under_another_agents_session_is_an_agents() {
        let reg = |id: &str, pid: u32| gruntas_harness::protocol::Registration { session_id: id.into(), harness: gruntas_harness::protocol::PluginHarness::Claude, harness_pid: Some(pid), config_home: None, cwd: None, repository: None, transcript_path: None, attendance: None };
        assert!(started_by_agent(&[reg("child", 200), reg("parent", 100)]));
        assert!(!started_by_agent(&[reg("child", 200)]));
        assert!(!started_by_agent(&[reg("before-clear", 200), reg("after-clear", 200)]));
        assert!(!started_by_agent(&[]));
    }

    #[test]
    fn mem03_not_saved_unknown_id_and_full_list() {
        use gruntas_client::assistant::StoreRefusal;
        use gruntas_client::memory::MemoryRefusal;
        let down = MemoryError::Store(StoreRefusal { code: "registry_unreachable".into(), message: "connection refused".into() });
        let (text, data) = refused(&down).unwrap();
        assert_eq!(text, format!("Not saved: the registry could not be reached or refused: connection refused\n{SHOW}"));
        assert_eq!((data["saved"].as_bool(), data["code"].as_str()), (Some(false), Some("registry_unreachable")));
        let e = refused(&MemoryError::Memory(MemoryRefusal::UnknownNote { id: "deadbeef".into() })).unwrap_err();
        assert_eq!(e.code(), "unknown_note");
        assert!(e.fix().contains("No note has id deadbeef."), "{}", e.fix());
        let e = refused(&MemoryError::Memory(MemoryRefusal::ListFull { scope: Scope::Everywhere, bytes: 9000 })).unwrap_err();
        assert_eq!(e.code(), "list_full");
        assert!(e.fix().contains("Make room first: replace a note with a shorter one, merge two notes into one, or forget one no longer needed; then save again."), "{}", e.fix());
    }
}
