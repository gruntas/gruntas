//! `gruntas memory` (the memory spec, D10; R-MEM-18): the everywhere list
//! and the current project's, each note with its id and date, newest
//! first; `--json` returns them as data. The memory is refreshed from the
//! registry first (`gruntas_harness::sync::memory::refresh`); when that
//! fails this machine's copy is shown, and why said on stderr.

use super::synced::{keys, signed};
use super::Ctx;
use crate::output::Format;
use gruntas_api::{fail, Error};
use gruntas_client::memory::Note;
use gruntas_harness::sync::memory::{self as memory, Me};
use serde_json::{json, Value};

/// `gruntas memory`.
pub(super) fn memory(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    if let Some(extra) = args.first() {
        return Err(fail("bad_arguments", format!("gruntas memory takes no argument, and {extra} was given")));
    }
    let k = keys(ctx)?;
    let api = signed(ctx, &k, "gruntas memory")?;
    let home = super::chain::home(ctx)?;
    let signing = k.signing()?;
    let store = gruntas_harness::sync::records::Registry(&api);
    let (held, refused, aside) = match api.user_id() {
        Ok(user) => {
            let me = Me { store: &store, user: &user, chain: &k.chain, keys: &k.user, device: k.device, signing: &signing, home: &home };
            let c = memory::refresh(&me);
            (c.held, c.refused.map(|e| (e.code().to_string(), e.to_string())), c.aside)
        }
        Err(e) => {
            let person = memory::kept_person(&home);
            (person.as_ref().and_then(|p| memory::kept(&home, p)), Some((e.code(), e.to_string())), person.map(|p| memory::kept_aside(&home, &p)).unwrap_or_default())
        }
    };
    let aside: Vec<Note> = aside.everywhere.iter().chain(aside.projects.values().flatten()).cloned().collect();
    if !aside.is_empty() {
        let _ = writeln!(ctx.io.stderr, "{} notes this machine read before a machine was removed did not fit in your memory: they are kept aside on this machine ({}), in --json as aside.", aside.len(), memory::ASIDE_FILE);
    }
    let key = gruntas_harness::daemon::dir(ctx.io.env).ok().zip(std::env::current_dir().ok()).and_then(|(dir, cwd)| memory::project_key(&dir, &cwd));
    let all = held.map(|h| h.memory).unwrap_or_default();
    let (everywhere, project) = memory::lists(&all, key.as_deref());
    if let Some((_, why)) = &refused {
        let _ = writeln!(ctx.io.stderr, "Showing this machine's copy of your memory: {why}");
    }
    let text = render(&everywhere, key.as_deref().map(|k| (k, project.as_slice())));
    if ctx.format == Format::Human {
        let _ = write!(ctx.io.stdout, "{text}");
        return Ok(());
    }
    let summary = text.lines().next().unwrap_or_default().to_string();
    let mut v = data(&everywhere, key.as_deref().map(|k| (k, project.as_slice())), refused.as_ref());
    v["aside"] = aside.iter().map(note).collect();
    super::sessions::emit_data(ctx, v, summary)
}

/// What the command prints: each list under its heading, a note a line,
/// newest first; one line when there are no notes at all. gruntas_remember's
/// op list says the same.
pub(super) fn render(everywhere: &[Note], project: Option<(&str, &[Note])>) -> String {
    if everywhere.is_empty() && project.is_none_or(|(_, n)| n.is_empty()) {
        return "No notes in your memory yet.\n".to_string();
    }
    let mut out = String::new();
    let mut list = |heading: String, notes: &[Note]| {
        out.push_str(&heading);
        out.push('\n');
        if notes.is_empty() {
            out.push_str("  No notes yet.\n");
        }
        for n in notes {
            out.push_str(&format!("  {}  {}  {}\n", n.id, n.date(), n.text));
        }
    };
    list("Everywhere".to_string(), everywhere);
    if let Some((key, notes)) = project {
        list(format!("This project ({key})"), notes);
    }
    out
}

fn note(n: &Note) -> Value {
    json!({ "id": n.id, "text": n.text, "date": n.date(), "saved": n.saved })
}

/// What `--json` returns: both lists, newest first, and why the registry's
/// copy was not taken, if it was not.
fn data(everywhere: &[Note], project: Option<(&str, &[Note])>, refused: Option<&(String, String)>) -> Value {
    json!({
        "everywhere": everywhere.iter().map(note).collect::<Vec<_>>(),
        "project": project.map(|(key, notes)| json!({ "key": key, "notes": notes.iter().map(note).collect::<Vec<_>>() })),
        "refused": refused.map(|(code, message)| json!({ "code": code, "message": message })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: &str, saved: &str, text: &str) -> Note {
        Note { id: id.into(), text: text.into(), saved: saved.into() }
    }

    /// R-MEM-18: both lists with ids and dates; data with --json; one line
    /// when there are no notes.
    #[test]
    fn mem02_gruntas_memory_prints_both_lists_with_ids_and_dates_json_returns_data_and_no_notes_is_one_line() {
        let everywhere = [n("0a1b2c3d", "2026-12-31T10:00:00Z", "Answer in British English")];
        let project = [n("5e6f7a8b", "2026-12-30T09:00:00Z", "Use pnpm, never npm: the lockfile is pnpm's")];
        assert_eq!(
            render(&everywhere, Some(("github.com/acme/app", &project))),
            "Everywhere\n  0a1b2c3d  2026-12-31  Answer in British English\nThis project (github.com/acme/app)\n  5e6f7a8b  2026-12-30  Use pnpm, never npm: the lockfile is pnpm's\n"
        );
        assert_eq!(render(&everywhere, None), "Everywhere\n  0a1b2c3d  2026-12-31  Answer in British English\n");
        assert_eq!(render(&[], Some(("github.com/acme/app", &project))).lines().nth(1), Some("  No notes yet."));

        let none = render(&[], Some(("github.com/acme/app", &[])));
        assert_eq!(none, "No notes in your memory yet.\n");
        assert_eq!(none.lines().count(), 1);
        assert_eq!(render(&[], None), none);

        let v = data(&everywhere, Some(("github.com/acme/app", &project)), None);
        assert_eq!(v["everywhere"][0], json!({ "id": "0a1b2c3d", "text": "Answer in British English", "date": "2026-12-31", "saved": "2026-12-31T10:00:00Z" }));
        assert_eq!(v["project"]["key"], "github.com/acme/app");
        assert_eq!(v["project"]["notes"][0]["id"], "5e6f7a8b");
        assert!(v["refused"].is_null());
        let v = data(&[], None, Some(&("registry_unreachable".into(), "down".into())));
        assert_eq!((v["everywhere"].as_array().map(Vec::len), v["project"].is_null(), v["refused"]["code"].as_str()), (Some(0), true, Some("registry_unreachable")));
    }
}
