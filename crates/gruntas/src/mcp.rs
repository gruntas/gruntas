//! gruntas over MCP stdio, for agents that cannot shell out. A client, not a
//! second implementation: every tool goes through the same registry client
//! and renderers the CLI uses, and a failure comes back as a tool result with
//! the registry's fix line rather than as a transport error.
//!
//! gruntas_push is confined to a root. In the CLI a person types the path; here
//! a model picks it, and a model reads repository files, web pages and issue
//! bodies — so without the boundary, a prompt injection anywhere turns push
//! into "publish any file on this machine".

use crate::output::{self, Paste};
use crate::runctx::{self, Link, Overrides};
use gruntas_api::slug::{KIND_ARTIFACT, KIND_RUN, parse_slug};
use gruntas_api::{Artifact, Client, Error, Run, VISIBILITY_PRIVATE, fail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// The god agent's tools (D1, D2).
#[cfg(all(feature = "harness", unix))]
mod god;
#[cfg(all(feature = "harness", unix))]
pub(crate) use god::{of_project, told_changes};

/// gruntas_start, Direction's entrance for agents (R-DIR-13).
#[cfg(all(feature = "harness", unix))]
mod start;

/// Lists and decisions' tools (lists-and-decisions spec, D12).
#[cfg(all(feature = "harness", unix))]
pub(crate) mod lists;

/// gruntas_projects (the projects spec, D19).
#[cfg(all(feature = "harness", unix))]
mod projects;

const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_LINE: usize = 4 << 20;

pub struct Server<'a> {
    pub client: Client,
    pub env: &'a dyn Fn(&str) -> String,
    pub version: String,
    /// The upload root; the working directory when empty.
    pub root: String,
    /// Why the server holds no key although one was asked for — a checkout
    /// pinned to a workspace this machine has no key for. Writes are refused
    /// rather than landing anonymously.
    pub workspace_err: Option<Error>,
}

fn instructions() -> String {
    format!(
        "gruntas turns local files into permalinks, one artifact per file, grouped under a
run that carries the metadata about where they came from.

Call gruntas_push with the paths you want to share. Every artifact comes back in
two paste-ready forms and you must pick by destination. For a public artifact,
which is what a push is unless it asks otherwise:

  - markdown  {}
  - url       {}

Pasting the markdown form into Slack shows raw text; pasting the bare URL into a
GitHub comment shows a plain link with no image. Neither surface renders the
other's form, so choose deliberately.

Those two lines describe a public artifact and nothing else. Every result labels
its own two forms, and a private artifact's labels say something different: the
image still embeds anywhere, because its byte URL is itself the authorization,
but the card behind it opens only for a signed-in workspace member and unfurls
nowhere. Read the labels on the result rather than these two lines — and never
tell somebody a link will preview without having read them.

If a push comes back anonymous, each artifact carries a claim_token. Spending it
— gruntas_claim_artifact, or `gruntas claim <slug> <token>` — is the only way to
keep that upload past its expiry, and anyone holding the token can do it. Treat
it as a secret: give it to the human, never paste it into a pull request, an
issue or a chat message. An anonymous upload belongs to no run, so pass the run
to gruntas_claim_artifact if the upload should be grouped with the rest of them.

gruntas_push only uploads files from the working directory and below. Anything
outside it is refused, symlinks included, and credential files are refused even
inside it — .env, .ssh, .aws, .netrc, private keys, credentials.json, and
anything in gruntas's own home (~/.gruntas). An artifact
is published at a URL that needs no credential to read — `private: true` narrows
who finds the card, not who can fetch the bytes off the link — so do not try to
route around this: if a file you were asked to share sits elsewhere, say so and
let the human move it.",
        output::EMBED_SURFACES,
        output::LINK_SURFACES
    )
}

/// Names that hold credentials wherever they sit: nobody publishes these on
/// purpose, and the cost of refusing is an error message.
const SECRET_NAMES: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    ".docker",
    ".env",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    "credentials.json",
    ".gruntas",
    ".krowk",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
];

/// gruntas's home, wherever `GRUNTAS_HOME` put it, the default `~/.gruntas`,
/// the old `~/.krowk` it was copied from, and a move's staging directory and lock beside
/// each: their keys, logins and sessions are never published, whatever the
/// path is called.
fn in_gruntas_home(real: &Path) -> bool {
    gruntas_api::home::fenced(&gruntas_api::home::process_env)
        .iter()
        .any(|h| gruntas_api::home::holds(h, real))
}

fn secret_component(path: &Path) -> Option<String> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .find(|part| {
            let lower = part.to_lowercase();
            SECRET_NAMES.contains(&lower.as_str()) || lower.starts_with(".env.")
        })
}

impl Server<'_> {
    /// The root, resolved. `/`, the home directory and anything under a
    /// credential directory are refused: `~/.ssh` sits inside a root that broad.
    fn resolve_root(&self) -> Result<PathBuf, Error> {
        let root = if self.root.is_empty() {
            std::env::current_dir().map_err(|e| {
                fail(
                    "no_working_directory",
                    format!("cannot determine the working directory: {e}"),
                )
            })?
        } else {
            PathBuf::from(&self.root)
        };
        let abs = std::path::absolute(&root).map_err(|e| {
            fail(
                "bad_root",
                format!("cannot resolve {}: {e}", root.display()),
            )
        })?;
        let abs = abs.canonicalize().unwrap_or(abs);
        if abs == Path::new("/") {
            return Err(fail(
                "root_too_broad",
                "the upload root is / — start the server in a project directory, or pass --root",
            ));
        }
        if let Some(home) = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            && abs == home.canonicalize().unwrap_or(home)
        {
            return Err(fail(
                "root_too_broad",
                "the upload root is the home directory, which holds ~/.ssh and ~/.aws — start the server in a project directory, or pass --root",
            ));
        }
        if in_gruntas_home(&abs) {
            return Err(fail(
                "root_too_broad",
                "the upload root is inside gruntas's home, which holds its keys and logins — start the server in a project directory, or pass --root",
            ));
        }
        if let Some(name) = secret_component(&abs) {
            return Err(fail(
                "root_too_broad",
                format!(
                    "the upload root is inside {name}, which holds credentials — start the server in a project directory, or pass --root"
                ),
            ));
        }
        Ok(abs)
    }
}

/// A path allowed to be pushed: resolved through its symlinks before the
/// check, inside the root, no credential name on the way, and not a file with
/// a second name — a hard link is a key outside the root with nothing to resolve.
/// A relative path resolves from `base`: the working directory when it is
/// empty, the session's for the harness's `publish`.
fn permit(root: &Path, base: &Path, path: &str) -> Result<String, Error> {
    let real = std::fs::canonicalize(base.join(path)).map_err(|_| {
        fail(
            "file_unreadable",
            format!("cannot read `{path}` — paths resolve from the working directory"),
        )
    })?;
    let Ok(rel) = real.strip_prefix(root) else {
        return Err(fail(
            "outside_root",
            format!(
                "`{path}` is outside {} — gruntas_push only uploads files from the working directory",
                root.display()
            ),
        ));
    };
    if let Some(name) = secret_component(rel) {
        return Err(fail(
            "secret_path",
            format!(
                "`{path}` is a credential file (`{name}`) — refusing to publish it at a public URL"
            ),
        ));
    }
    if in_gruntas_home(&real) {
        return Err(fail(
            "secret_path",
            format!(
                "`{path}` is inside gruntas's home, which holds its keys and logins — refusing to publish it at a public URL"
            ),
        ));
    }
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(&real) {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() > 1 {
            return Err(fail(
                "hard_linked",
                format!(
                    "`{path}` has more than one name on disk, so it may be a file from outside {} — copy it in and push the copy",
                    root.display()
                ),
            ));
        }
    }
    Ok(real.to_string_lossy().into_owned())
}

#[derive(Deserialize)]
struct Request {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: String,
    #[serde(default)]
    params: Option<Value>,
}

fn rpc_error(code: i64, message: &str) -> Value {
    json!({ "code": code, "message": message })
}

impl Server<'_> {
    /// One JSON-RPC message per line, answered in order; notifications (no id)
    /// are dispatched and not answered.
    pub fn serve(&self, input: impl BufRead, out: &mut impl Write) -> std::io::Result<()> {
        let mut input = input;
        loop {
            // Bounded before it is buffered: a peer that never sends a
            // newline costs MAX_LINE bytes, not whatever it sends.
            let mut line = Vec::new();
            let n = std::io::Read::take(&mut input, MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.len() > MAX_LINE {
                return Err(std::io::Error::other(format!(
                    "mcp: message longer than {MAX_LINE} bytes"
                )));
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let response = match serde_json::from_slice::<Request>(&line) {
                Err(_) => {
                    let message = if serde_json::from_slice::<Value>(&line).is_ok() {
                        rpc_error(-32600, "the message is JSON but not a Request object")
                    } else {
                        rpc_error(-32700, "the message is not JSON")
                    };
                    Some(json!({ "jsonrpc": "2.0", "id": null, "error": message }))
                }
                Ok(req) if req.method.is_empty() => Some(json!({
                    "jsonrpc": "2.0", "id": null,
                    "error": rpc_error(-32600, "the message is JSON but not a Request object"),
                })),
                Ok(req) => {
                    // A tool that waits says how it goes meanwhile:
                    // notifications written as they come, before its answer.
                    let result = self.dispatch(&req, &mut |note| {
                        let _ = writeln!(out, "{note}").and_then(|()| out.flush());
                    });
                    req.id.filter(|id| !id.is_null()).map(|id| match result {
                        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
                    })
                }
            };
            if let Some(response) = response {
                writeln!(out, "{response}")?;
                out.flush()?;
            }
        }
        Ok(())
    }

    fn dispatch(&self, req: &Request, notify: &mut dyn FnMut(Value)) -> Result<Value, Value> {
        match req.method.as_str() {
            "initialize" => {
                let requested = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let bad_version = req
                    .params
                    .as_ref()
                    .and_then(|p| p.get("protocolVersion"))
                    .is_some_and(|v| !v.is_string() && !v.is_null());
                if bad_version
                    || req
                        .params
                        .as_ref()
                        .is_some_and(|p| !p.is_object() && !p.is_null())
                {
                    return Err(rpc_error(-32602, "initialize params are not an object"));
                }
                let version = PROTOCOLS
                    .iter()
                    .find(|v| **v == requested)
                    .unwrap_or(&PROTOCOLS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "gruntas", "version": self.version },
                    "instructions": instructions(),
                }))
            }
            "notifications/initialized" => Ok(Value::Null),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tool_schemas() })),
            "tools/call" => self.call(req.params.as_ref(), notify),
            other => Err(rpc_error(-32601, &format!("unknown method {other}"))),
        }
    }

    fn call(&self, params: Option<&Value>, notify: &mut dyn FnMut(Value)) -> Result<Value, Value> {
        let name = params
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .ok_or_else(|| rpc_error(-32602, "tools/call needs a name and arguments"))?;
        let args = params
            .and_then(|p| p.get("arguments"))
            .cloned()
            .unwrap_or(Value::Null);
        // Only gruntas_collect waits long enough to say how it goes.
        #[cfg(not(all(feature = "harness", unix)))]
        let _ = notify;
        let outcome = match name {
            "gruntas_push" => self.push(&args),
            "gruntas_list_artifacts" => self.list_artifacts(&args),
            "gruntas_get_artifact" => self.get_artifact(&args),
            "gruntas_history" => self.history(&args),
            "gruntas_claim_artifact" => self.claim_artifact(&args),
            "gruntas_get_run" => self.get_run(),
            "gruntas_verify_key" => self.verify_key(),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_delegate" => delegate(&args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_collect" => collect(
                &args,
                progress_sink(params, notify)
                    .as_mut()
                    .map(|s| s as &mut dyn FnMut(f64, u64, String)),
            ),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_run" => run(
                &args,
                progress_sink(params, notify)
                    .as_mut()
                    .map(|s| s as &mut dyn FnMut(f64, u64, String)),
            ),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_machines" => machines(),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_backlog" => backlog(&args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_rename" | "gruntas_alias" => crate::cli::rename_tool(name, &args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_wake" => crate::cli::wake_tool(&args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_doctor" => doctor(self.env, &args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_clusters" => clusters(&args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_invite" => invite(self.env, &args),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_session_info" => session_info(self.env),
            #[cfg(all(feature = "harness", unix))]
            "gruntas_report" => report(self.env, &self.version, &args),
            other => {
                #[cfg(all(feature = "harness", unix))]
                let god = god::call(other, &args)
                    .or_else(|| lists::call(other, &args, self.env, &self.version))
                    .or_else(|| projects::call(other, &args, self.env))
                    .or_else(|| start::call(other, &args, self.env));
                #[cfg(not(all(feature = "harness", unix)))]
                let god: Option<Outcome> = None;
                match god {
                    Some(outcome) => outcome,
                    None => return Err(rpc_error(-32602, &format!("unknown tool {other}"))),
                }
            }
        };
        Ok(match outcome {
            Ok((text, structured)) => tool_result(&text, Some(structured), false),
            Err(e) => tool_result(&describe_error(&e), Some(json!(e.body)), true),
        })
    }
}

/// `publish`, the harness's evidence tool (R-EVID-1): gruntas_push for a gruntas
/// session, run with the session's working directory as the root, so its
/// confinement, its credential-file and hard-link refusals are gruntas_push's
/// own, unchanged. With a key, the session's first publish opens its run —
/// the session recorded on it — and every artifact is tagged with the
/// session (`krowk.session`) and attached to that run; without one the
/// upload is anonymous and belongs to no run, and the result says where to
/// look.
#[cfg(feature = "harness")]
impl Server<'_> {
    pub fn publish(
        &self,
        req: &gruntas_harness::evidence::PublishRequest,
    ) -> Result<gruntas_harness::evidence::Published, String> {
        self.publish_session(req).map_err(|e| describe_error(&e))
    }

    fn publish_session(
        &self,
        req: &gruntas_harness::evidence::PublishRequest,
    ) -> Result<gruntas_harness::evidence::Published, Error> {
        let keyed = self.authenticated() && self.workspace_err.is_none();
        let mut run = req.run.clone();
        if run.is_none() && keyed {
            // A publish that would be refused opens no run.
            let root = self.resolve_root()?;
            for f in &req.files {
                permit(&root, &req.root, f)?;
            }
            let meta = runctx::resolve_in(
                self.env,
                Overrides {
                    session: req.session_id.clone(),
                    agent: "gruntas".into(),
                    client: format!("gruntas/{}", self.version),
                    ..Overrides::default()
                },
                Some(&req.root),
            );
            run = Some(
                self.client
                    .create_run(&serde_json::to_value(&meta).expect("metadata serializes"))?
                    .slug,
            );
        }
        let mut metadata = BTreeMap::new();
        if keyed {
            metadata.insert("krowk.session", req.session_id.clone());
            // What did the work, so the artifact's card can say which engine
            // and model its session ran on (R-EVID-2) without the registry
            // ever reading the session: a synced session is sealed, and the
            // card shows what the artifact carries and nothing else.
            let p = &req.producer;
            for (key, value) in [
                (runctx::ENGINE_KEY, &p.engine),
                ("gen_ai.request.model", &p.model),
                ("gen_ai.system", &p.provider),
            ] {
                if !value.is_empty() {
                    metadata.insert(key, value.clone());
                }
            }
            // Pushed by gruntas's engine, through its MCP server's code.
            metadata.insert("krowk.client", format!("gruntas/{}", self.version));
            if let Some(c) = &req.caption {
                metadata.insert(runctx::CAPTION_KEY, c.clone());
            }
        }
        // The harness is gruntas, as on the run: left to detection it names
        // whatever shell gruntas was started from, and the artifact's key wins
        // over the run's on a card, so it would contradict `krowk.engine`.
        let args = json!({ "files": req.files, "run": run.clone().unwrap_or_default(), "metadata": metadata, "agent": "gruntas" });
        let (_, pushed) = self.push_from(&req.root, &args)?;
        // A keyless upload's claim token is a secret the person spends:
        // what the model reads is logged, sent to the provider on every
        // later call and printed by stream-json, so it never carries one.
        // The claim command goes to the person alone.
        let mut artifacts: Vec<Artifact> =
            serde_json::from_value(pushed["artifacts"].clone()).unwrap_or_default();
        let opened: Option<Run> = pushed
            .get("run")
            .and_then(|r| serde_json::from_value(r.clone()).ok());
        let notes: Vec<String> = pushed
            .get("notes")
            .and_then(|n| serde_json::from_value(n.clone()).ok())
            .unwrap_or_default();
        let for_person: Vec<String> = artifacts
            .iter()
            .filter(|a| !a.claim_token.is_empty())
            .map(|a| format!("{} is anonymous and expires within the day — keep it with `{}` (the token is a secret, shown once: do not paste it anywhere public)", a.filename, output::claim_crumb(a).cmd))
            .collect();
        for a in &mut artifacts {
            a.claim_token.clear();
        }
        let (mut text, _) = render_push(&artifacts, opened.as_ref(), &notes);
        if !for_person.is_empty() {
            text += "\n\nThe command that keeps this anonymous upload past its expiry carries a secret, so it was shown to the person rather than to you.";
        }
        match &run {
            Some(r) => text += &format!("\n\nGrouped under run {r}, this gruntas session's run."),
            None => {
                text += "\n\nNo API key was found, so this upload is anonymous and belongs to no run — `gruntas doctor` shows where gruntas looks for one."
            }
        }
        Ok(gruntas_harness::evidence::Published {
            text,
            run,
            for_person,
        })
    }
}

fn tool_result(text: &str, structured: Option<Value>, is_error: bool) -> Value {
    let mut result = json!({ "content": [{ "type": "text", "text": text }], "isError": is_error });
    if let Some(s) = structured {
        result["structuredContent"] = s;
    }
    result
}

/// A failure for an agent to read: the code, the status, the fix, and
/// whether a retry could help.
fn describe_error(e: &Error) -> String {
    let mut first = format!("gruntas failed: {}", e.code());
    if e.status != 0 {
        first += &format!(" (HTTP {})", e.status);
    }
    let mut lines = vec![first];
    if !e.fix().is_empty() {
        lines.push(format!("fix: {}", e.fix()));
    }
    if e.retryable() {
        lines.push("this one is worth retrying".into());
    }
    lines.join("\n")
}

fn workspace_reason(e: &Error) -> String {
    if e.fix().is_empty() {
        e.code()
    } else {
        format!("{} — {}", e.code(), e.fix())
    }
}

type Outcome = Result<(String, Value), Error>;

/// Where a long tool call says how it goes, when its request asked to be
/// told (`_meta.progressToken`): each `(done, total, message)` becomes an
/// MCP `notifications/progress` for that token. None when it did not ask.
#[cfg_attr(not(all(feature = "harness", unix)), allow(dead_code))]
fn progress_sink<'a>(
    params: Option<&Value>,
    notify: &'a mut dyn FnMut(Value),
) -> Option<impl FnMut(f64, u64, String) + 'a> {
    let token = params?
        .get("_meta")?
        .get("progressToken")
        .filter(|t| t.is_string() || t.is_number())?
        .clone();
    Some(move |done: f64, total: u64, message: String| {
        notify(
            json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progressToken": token, "progress": done, "total": total, "message": message } }),
        );
    })
}

/// Arguments in the shape a tool's schema names, and nothing else: an
/// unexpected field is a misunderstanding, not something to drop silently.
fn arguments<T: for<'de> Deserialize<'de> + Default>(
    args: &Value,
    shape: &str,
) -> Result<T, Error> {
    if args.is_null() {
        return Ok(T::default());
    }
    serde_json::from_value(args.clone()).map_err(|e| {
        let msg = e.to_string();
        let why = if msg.contains("unknown field") {
            format!(
                "{} — this tool takes only the arguments in its schema",
                msg.split(" at line").next().unwrap_or(&msg)
            )
        } else {
            shape.to_string()
        };
        fail("bad_arguments", why)
    })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PushArgs {
    files: Vec<String>,
    run: String,
    title: String,
    pull_request: String,
    links: Vec<LinkArg>,
    references: Vec<String>,
    session: String,
    repo: String,
    commit: String,
    agent: String,
    metadata: BTreeMap<String, String>,
    private: bool,
    revises: Option<String>,
    note: String,
}

/// Strict where the top level is lenient, as Go's checkLinkFields is: a
/// misspelled `title` here would land an unlabelled link in public metadata.
#[derive(Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
struct LinkArg {
    url: String,
    title: String,
    rel: String,
}

impl Server<'_> {
    fn authenticated(&self) -> bool {
        self.client.authenticated()
    }

    fn push(&self, args: &Value) -> Outcome {
        self.push_from(Path::new(""), args)
    }

    /// gruntas_push, with relative paths resolved from `base`.
    fn push_from(&self, base: &Path, args: &Value) -> Outcome {
        let a: PushArgs = arguments(
            args,
            "the arguments are not the shape this tool takes: `files` is an array of paths, `links` an array of {url, title, rel} objects — see the tool's schema",
        )?;
        if a.files.is_empty() {
            return Err(fail("no_file", "pass at least one path in `files`"));
        }
        let links: Vec<Link> = a
            .links
            .iter()
            .map(|l| Link {
                url: l.url.clone(),
                title: l.title.clone(),
                rel: l.rel.clone(),
            })
            .collect();
        runctx::validate_links(&links)
            .map_err(|e| fail("bad_arguments", format!("`links`: {e}")))?;
        if let Some(e) = &self.workspace_err {
            return Err(e.clone());
        }
        if a.private && !self.authenticated() {
            return Err(gruntas_api::private_needs_key());
        }
        let note = a.note.trim().to_string();
        // Before anything is measured or sent: more than one file never
        // uploads the first.
        let revises = gruntas_api::spec::revision_target(
            a.files.len(),
            a.revises.as_deref().map(str::trim),
            &note,
            a.private,
            self.authenticated(),
        )?;
        let named_run = parse_slug(KIND_RUN, &a.run)?;
        let root = self.resolve_root()?;
        let files = a
            .files
            .iter()
            .map(|p| permit(&root, base, p))
            .collect::<Result<Vec<_>, _>>()?;
        let specs = files
            .iter()
            .map(|p| gruntas_api::spec::inspect(p))
            .collect::<Result<Vec<_>, _>>()?;

        let resolved = runctx::resolve_in(
            self.env,
            Overrides {
                repo: a.repo.clone(),
                commit: a.commit.clone(),
                agent: a.agent.clone(),
                pull_request: a.pull_request.clone(),
                links,
                references: a.references.clone(),
                session: a.session.clone(),
                title: a.title.clone(),
                client: format!("gruntas-mcp/{}", self.version),
            },
            (!base.as_os_str().is_empty()).then_some(base),
        );
        let (mut run, mut run_slug, mut own_run): (Option<Run>, String, bool) =
            (None, named_run.clone(), false);
        if run_slug.is_empty() && self.authenticated() {
            let created = self
                .client
                .create_run(&serde_json::to_value(&resolved).expect("metadata serializes"))?;
            run_slug = created.slug.clone();
            run = Some(created);
            own_run = true;
        }
        let work: Vec<&str> = [
            (!a.pull_request.is_empty(), "`pull_request`"),
            (!a.links.is_empty(), "`links`"),
            (!a.references.is_empty(), "`references`"),
            (!a.session.is_empty(), "`session`"),
            (!a.title.is_empty(), "`title`"),
        ]
        .into_iter()
        .filter_map(|(g, n)| g.then_some(n))
        .collect();
        let mut notes = Vec::new();
        if !self.authenticated() {
            let mut all = work.clone();
            if !a.metadata.is_empty() {
                all.push("`metadata`");
            }
            if !all.is_empty() {
                notes.push(format!(
                    "{} were not recorded: a keyless upload records no metadata, and opening a run needs an API key",
                    all.join(", ")
                ));
            }
        } else if !named_run.is_empty() && !work.is_empty() {
            notes.push(format!("{} were not recorded: run {named_run} already carries the metadata it was opened with", work.join(", ")));
        }

        let extras: Vec<(String, String)> = a.metadata.into_iter().collect();
        let stamp = self
            .authenticated()
            .then(|| resolved.artifact().with_extras(&extras));
        let mut artifacts: Vec<Artifact> = Vec::new();
        for mut spec in specs {
            spec.run = run_slug.clone();
            spec.revises = revises.clone();
            spec.note = note.clone();
            if a.private {
                spec.visibility = VISIBILITY_PRIVATE.into();
            }
            spec.metadata = stamp.clone();
            match self.client.push(&spec) {
                Ok(artifact) => artifacts.push(artifact),
                Err(e)
                    if !revises.is_empty()
                        && own_run
                        && self.client.finish_run(&run_slug).is_ok() =>
                {
                    return Err(e);
                }
                Err(mut e) => {
                    if !artifacts.is_empty() {
                        e.body.insert(
                            "uploaded_before_failure".into(),
                            json!(artifacts.iter().map(|x| x.url.clone()).collect::<Vec<_>>()),
                        );
                    }
                    if own_run {
                        e.body.insert("run".into(), json!(run_slug));
                        let finish = format!(
                            "the run is still open — close it with `gruntas runs finish {run_slug}`"
                        );
                        let fix = if e.fix().is_empty() {
                            finish
                        } else {
                            format!("{}; {finish}", e.fix())
                        };
                        e.body.insert("fix".into(), json!(fix));
                    }
                    return Err(e);
                }
            }
        }
        if own_run {
            match self.client.finish_run(&run_slug) {
                Ok(finished) => run = Some(finished),
                Err(_) => notes.push(format!(
                    "run {run_slug} could not be finished — retry `gruntas runs finish {run_slug}`"
                )),
            }
        }
        Ok(render_push(&artifacts, run.as_ref(), &notes))
    }

    fn list_artifacts(&self, args: &Value) -> Outcome {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            limit: i64,
            before: String,
        }
        let a: Args = arguments(args, "`limit` must be a number and `before` a slug")?;
        if let Some(e) = &self.workspace_err {
            return Err(e.clone());
        }
        let page = self.client.list_artifacts(a.before.trim(), a.limit)?;
        let mut lines = Vec::new();
        if page.artifacts.is_empty() {
            lines.push("No artifacts in this workspace yet.".to_string());
        }
        for x in &page.artifacts {
            let mut line = format!(
                "{}  {}  {}  {}",
                x.slug,
                x.filename,
                output::human_bytes(x.byte_size),
                x.url
            );
            if x.state != "ready" {
                line += &format!("  ({})", x.state);
            }
            lines.push(line);
        }
        if !page.next.is_empty() {
            lines.extend([
                String::new(),
                format!("More: pass before={} for the next page.", page.next),
            ]);
        }
        Ok((
            lines.join("\n"),
            serde_json::to_value(&page).expect("page serializes"),
        ))
    }

    fn get_artifact(&self, args: &Value) -> Outcome {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            slug: String,
        }
        let a: Args = arguments(args, "`slug` must be a string")?;
        if a.slug.trim().is_empty() {
            return Err(fail("missing_slug", "pass the artifact slug, e.g. art_..."));
        }
        let artifact = self
            .client
            .show_artifact(&parse_slug(KIND_ARTIFACT, &a.slug)?)?;
        Ok(render(&artifact))
    }

    /// The chain's ledger (R-REV-33): one row per revision for the text, and
    /// the registry's export as the structured result.
    fn history(&self, args: &Value) -> Outcome {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            slug: String,
        }
        let a: Args = arguments(args, "`slug` must be a string")?;
        if a.slug.trim().is_empty() {
            return Err(fail("missing_slug", "pass the artifact slug, e.g. art_..."));
        }
        let export = self
            .client
            .revisions(&parse_slug(KIND_ARTIFACT, &a.slug)?)?;
        Ok((crate::output::history::lines(&export).join("\n"), export))
    }

    fn claim_artifact(&self, args: &Value) -> Outcome {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Args {
            slug: String,
            claim_token: String,
            run: String,
        }
        let a: Args = arguments(args, "`slug`, `claim_token` and `run` must be strings")?;
        if a.slug.trim().is_empty() {
            return Err(fail("no_artifact", "pass the artifact slug, e.g. art_..."));
        }
        if a.claim_token.trim().is_empty() {
            return Err(fail(
                "missing_claim",
                "pass the claim_token the anonymous push returned",
            ));
        }
        if let Some(e) = &self.workspace_err {
            return Err(e.clone());
        }
        let slug = parse_slug(KIND_ARTIFACT, &a.slug)?;
        let run = parse_slug(KIND_RUN, &a.run)?;
        let mut artifact = self.client.claim_artifact(&slug, a.claim_token.trim())?;
        if !run.is_empty() {
            artifact = self.client.attach_run(&artifact.slug, &run).map_err(|mut e| {
                e.body.insert("claimed".into(), json!(artifact.slug));
                let retry = "the upload is claimed and kept, only the run is not attached — call gruntas_claim_artifact again with the same slug and claim_token, and a run this workspace holds; claiming twice with the same key is the same success";
                let fix = if e.fix().is_empty() { retry.to_string() } else { format!("{}; {retry}", e.fix()) };
                e.body.insert("fix".into(), json!(fix));
                e
            })?;
        }
        let (mut text, structured) = render(&artifact);
        if !run.is_empty() {
            text += &format!("\n\nGrouped under run {run}.");
        } else if artifact.run_slug().is_empty() {
            text += "\n\nIt belongs to no run. A run is where the pull request, commit and session are recorded — call \
                     gruntas_claim_artifact again with the same slug and claim_token and a `run` this workspace holds to group \
                     it under one; claiming twice with the same key is the same success.";
        }
        Ok((text, structured))
    }

    fn get_run(&self) -> Outcome {
        let m = runctx::resolve(
            self.env,
            Overrides {
                client: format!("gruntas-mcp/{}", self.version),
                ..Overrides::default()
            },
        );
        let mut lines = vec!["Run context detected for this working directory:".to_string()];
        for (label, value) in [
            ("repo", &m.repo_name),
            ("commit", &m.commit),
            ("branch", &m.branch),
            ("agent", &m.harness),
            ("pull request", &m.change_url),
        ] {
            if !value.is_empty() {
                lines.push(format!("  {label:<12} {value}"));
            }
        }
        if lines.len() == 1 {
            lines.push("  nothing detected — not a git checkout, or no remote".into());
        }
        lines.extend([
            String::new(),
            "Every push attaches this automatically; pass repo, commit or agent to override."
                .into(),
        ]);
        Ok((
            lines.join("\n"),
            serde_json::to_value(&m).expect("metadata serializes"),
        ))
    }

    fn verify_key(&self) -> Outcome {
        if let Some(e) = &self.workspace_err {
            return Ok((
                format!(
                    "This server has no API key, and it was meant to have one: {}\n\nUploads, claims and listings are refused rather \
                     than landing in the anonymous workspace, because this checkout's config names a workspace of its own. Looking up \
                     an artifact still works. Fix the key or the config and restart the server.",
                    workspace_reason(e)
                ),
                json!({ "authenticated": false, "workspace_error": workspace_reason(e) }),
            ));
        }
        if !self.authenticated() {
            return Ok((
                "No API key is configured, so pushes will be anonymous: they expire within a day and come back with a claim token.\n\n\
                 Set GRUNTAS_TOKEN, or run `gruntas login --token krowk_sk_...`."
                    .into(),
                json!({ "authenticated": false }),
            ));
        }
        let key = self.client.verify_key()?;
        let mut lines = vec![
            format!("Key {} is valid.", key.key_id),
            format!("  workspace  {}", key.workspace),
        ];
        if !key.name.is_empty() {
            lines.push(format!("  name       {}", key.name));
        }
        if !key.expires_at.is_empty() {
            lines.push(format!("  expires    {}", key.expires_at));
        }
        Ok((
            lines.join("\n"),
            serde_json::to_value(&key).expect("key serializes"),
        ))
    }
}

fn paste_of(a: &Artifact) -> Paste {
    Paste {
        markdown: output::block_for(a),
        url: output::card_for(a),
        destinations: a
            .paste
            .as_ref()
            .map(|p| p.destinations.clone())
            .unwrap_or_default(),
    }
}

/// One artifact for an agent: the record, its relative expiry (a number
/// reads better than "tomorrow" here), both paste forms labelled honestly,
/// and the claim command when there is one.
fn artifact_lines(a: &Artifact, paste: &Paste) -> Vec<String> {
    let mut lines = vec![format!(
        "Artifact {} — {}, {}",
        a.slug,
        a.filename,
        output::human_bytes(a.byte_size)
    )];
    let expiry = output::relative_expiry(&a.expires_at, jiff::Timestamp::now());
    if !expiry.is_empty() {
        lines.push(expiry);
    }
    lines.extend([
        String::new(),
        format!("Paste into {}:", output::markdown_surfaces_for(a)),
        paste.markdown.clone(),
        String::new(),
        format!("Paste into {}:", output::link_surfaces_for(a)),
        paste.url.clone(),
    ]);
    if !a.claim_token.is_empty() {
        lines.extend([
            String::new(),
            "This upload is anonymous and nobody owns it yet. The command below adopts it —".into(),
            "the token is a secret, so hand it to the human and do not paste it anywhere public:"
                .into(),
            output::claim_crumb(a).cmd,
        ]);
    }
    lines
}

fn render(a: &Artifact) -> (String, Value) {
    let paste = paste_of(a);
    (
        artifact_lines(a, &paste).join("\n"),
        json!({ "artifact": a, "paste": paste }),
    )
}

fn render_push(artifacts: &[Artifact], run: Option<&Run>, notes: &[String]) -> (String, Value) {
    let mut lines = Vec::new();
    let mut pastes = Vec::new();
    for (i, a) in artifacts.iter().enumerate() {
        if i > 0 {
            lines.push(String::new());
        }
        let paste = paste_of(a);
        if let Some(rev) = &a.revision {
            lines.push(format!(
                "Pushed v{} of {} (head {}).",
                rev.n, rev.chain, rev.head
            ));
        }
        lines.extend(artifact_lines(a, &paste));
        pastes.push(paste);
    }
    if let Some(run) = run {
        lines.extend([
            String::new(),
            format!("Grouped under run {} ({}).", run.slug, run.status),
        ]);
    }
    for note in notes {
        lines.extend([String::new(), format!("Note: {note}")]);
    }
    let mut structured = json!({ "artifacts": artifacts, "pastes": pastes });
    if let [
        Artifact {
            revision: Some(rev),
            ..
        },
    ] = artifacts
    {
        structured["revision"] =
            json!({ "n": rev.n, "of": rev.of, "chain": rev.chain, "head": rev.head });
    }
    if let Some(run) = run {
        structured["run"] = json!(run);
    }
    if !notes.is_empty() {
        structured["notes"] = json!(notes);
    }
    (lines.join("\n"), structured)
}

/// gruntas_delegate, gruntas_collect and gruntas_machines (R-ALLOC-11, D18): the
/// supervisor's side of automatic allocation for a Claude Code or Codex that
/// runs with gruntas-mcp added. Placement, the job, the child's result and its
/// landing in the working tree are `Placer`'s, the one gruntas's own agent
/// places its subagents with; this is the tools around it. Tasks live in this
/// process: they do not survive a restart.
#[cfg(all(feature = "harness", unix))]
mod delegation {
    use super::*;
    use gruntas_harness::protocol::PermissionMode;
    use gruntas_harness::sync::placement::{self, Failure, Handle, HostPin, Progress};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// How long gruntas_collect waits when it is not told, and the most it
    /// will: under the 1800 s Claude Code gives one tool call.
    const WAIT: u64 = 540;
    const WAIT_MOST: u64 = 1500;
    /// How often a wait says how it goes, to a caller that asked.
    const PROGRESS_EVERY: Duration = Duration::from_secs(30);
    /// The tasks this connection delegated, oldest first, with when.
    static DELEGATED: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    const DELEGATED_KEPT: usize = 256;
    /// Which of them are gruntas_run's commands (FL25), whose answer is a
    /// command's.
    static RUNS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct RunArgs {
        command: String,
        host: String,
        needs: Vec<String>,
        artifacts: Vec<String>,
        wait_seconds: Option<u64>,
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct DelegateArgs {
        task: String,
        host: String,
        model: String,
        needs: Vec<String>,
        /// `now` (the default) or `idle` (FL19).
        priority: String,
        /// Keep running after this process exits (FL19). An idle task
        /// always is.
        detach: bool,
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct CollectArgs {
        task_id: String,
        wait_seconds: Option<u64>,
        /// Cancel the task rather than wait for it (FL19).
        cancel: bool,
    }

    /// A backlog task's state as gruntas_collect and gruntas_backlog say it.
    fn backlog_answer(t: &gruntas_client::store::backlog::BacklogTask) -> (String, Value) {
        let mut data = crate::cli::backlog::row(t, false);
        data["status"] = json!(t.state.word());
        (
            format!("Backlog task {}: {}", t.task, crate::cli::backlog::told(t)),
            data,
        )
    }

    pub fn backlog(args: &Value) -> Outcome {
        let id = args
            .get("task_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !id.is_empty() {
            let t = crate::cli::backlog::here(|ctx| crate::cli::backlog::find(ctx, &id))
                .ok_or_else(|| {
                    fail(
                        "unknown_task",
                        format!(
                            "no backlog task {id}: gruntas_backlog without a task_id lists them"
                        ),
                    )
                })?;
            let (text, mut data) = backlog_answer(&t);
            data["prompt"] = json!(t.prompt);
            return Ok((text, data));
        }
        let all = crate::cli::backlog::here(crate::cli::backlog::all)
            .map_err(|e| fail(&e.code(), e.fix()))?;
        let rows: Vec<Value> = all
            .iter()
            .map(|t| crate::cli::backlog::row(t, false))
            .collect();
        let text = if all.is_empty() {
            "The backlog is empty.".to_string()
        } else {
            all.iter()
                .map(|t| {
                    format!(
                        "{}  {:?}  {}  {}",
                        t.task,
                        t.priority,
                        t.state.word(),
                        t.description
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok((text, json!({ "tasks": rows })))
    }

    fn handle(id: &str) -> Result<Handle, Error> {
        let cwd = std::env::current_dir().map_err(|e| {
            fail(
                "no_working_directory",
                format!("the working directory is not readable: {e}"),
            )
        })?;
        Ok(Handle {
            id: id.to_string(),
            cwd,
        })
    }

    fn no_sync() -> Error {
        fail(
            "no_machines",
            "gruntas is not set up to sync on this machine, so there is nowhere else to run a task: `gruntas` on this machine, then on each of your others",
        )
    }

    pub fn delegate(args: &Value) -> Outcome {
        let a: DelegateArgs = arguments(
            args,
            "gruntas_delegate takes a task, and optionally a host and a model",
        )?;
        if a.task.trim().is_empty() {
            return Err(fail(
                "bad_arguments",
                "gruntas_delegate needs a task: what the other agent should do, in full, since it starts with none of this conversation",
            ));
        }
        let host = match a.host.trim() {
            "" => None,
            h => Some(
                HostPin::parse(h)
                    .map_err(|e| fail("bad_arguments", format!("invalid host: {e}")))?,
            ),
        };
        // What it needs of its machine (FL13): a tag gruntas does not know
        // is refused with those it does.
        let needs: Vec<String> = a
            .needs
            .iter()
            .map(|n| n.trim().to_ascii_lowercase())
            .filter(|n| !n.is_empty())
            .collect();
        if let Some(why) = gruntas_harness::features::unknown(&needs) {
            return Err(fail("bad_arguments", format!("invalid needs: {why}")));
        }
        let priority = match a.priority.trim() {
            "" | "now" => gruntas_client::store::backlog::Priority::Now,
            "idle" => gruntas_client::store::backlog::Priority::Idle,
            other => {
                return Err(fail(
                    "bad_arguments",
                    format!("invalid priority {other:?}: now, or idle"),
                ));
            }
        };
        // FL19: an idle task, or a detached one, goes to the backlog, which
        // outlives this process; it never lands in this working tree.
        if priority == gruntas_client::store::backlog::Priority::Idle || a.detach {
            if host.is_some() {
                return Err(fail(
                    "bad_arguments",
                    "a backlog task takes no host: it runs on whichever of your machines has room, or spare tokens",
                ));
            }
            let cwd = std::env::current_dir().map_err(|e| {
                fail(
                    "no_working_directory",
                    format!("the working directory is not readable: {e}"),
                )
            })?;
            let q = crate::cli::backlog::Queued {
                prompt: a.task,
                cwd,
                model: Some(a.model.trim().to_string()).filter(|m| !m.is_empty()),
                needs,
                priority,
            };
            let id = crate::cli::backlog::here(|ctx| crate::cli::backlog::queue(ctx, q))
                .map_err(|e| fail(&e.code(), e.fix()))?;
            let when = if priority == gruntas_client::store::backlog::Priority::Idle {
                "It runs when one of your machines is idle and an account has tokens that would otherwise go unused"
            } else {
                "It is placed now, by a process of its own that outlives this one"
            };
            return Ok((
                format!(
                    "Queued task {id} in the backlog. {when}. Its result is kept as a branch on the machine that runs it, not in this working tree: gruntas_collect or gruntas_backlog with this task_id says where it is, and gruntas_collect with cancel stops it."
                ),
                json!({ "task_id": id, "backlog": true, "priority": priority }),
            ));
        }
        let placer = crate::cli::placer().ok_or_else(no_sync)?;
        let cwd = std::env::current_dir().map_err(|e| {
            fail(
                "no_working_directory",
                format!("the working directory is not readable: {e}"),
            )
        })?;
        let model = gruntas_client::host_command::ModelChoice {
            instance: None,
            model: Some(a.model.trim().to_string()).filter(|m| !m.is_empty()),
        };
        let description: String = a
            .task
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(80)
            .collect();
        let sending_session = std::env::var("GRUNTAS_SESSION")
            .ok()
            .filter(|s| gruntas_harness::log::valid_id(s));
        let session_mode = sending_session.as_deref().and_then(session_mode);
        let spec = gruntas_harness::sync::placement::TaskSpec {
            description,
            prompt: a.task,
            cwd,
            host,
            model,
            budget: Default::default(),
            permission_mode: None,
            session_mode,
            store: None,
            sending_session,
            strict: false,
            needs,
            job: None,
            exec: None,
        };
        let h = placer.start(spec, gruntas_harness::sync::placement::Here::Worktree);
        started(&h.id);
        Ok((
            format!(
                "Started task {}. It is being placed on a machine with room; call gruntas_collect with this task_id to wait for it. Its changes land in this working tree when it finishes.",
                h.id
            ),
            json!({ "task_id": h.id }),
        ))
    }

    /// The mode a task delegated by `session` asks another machine for (A17):
    /// the session's own, as its last turn ran. None in `default`, which would hold back a machine whose settings let it edit,
    /// and for a session gruntas keeps no log of.
    fn session_mode(session: &str) -> Option<PermissionMode> {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let log = gruntas_harness::log::sessions_dir(&env)
            .ok()?
            .join(session)
            .join(gruntas_harness::log::EVENTS_FILE);
        let events = gruntas_harness::log::read_events(&log).ok()?;
        events
            .iter()
            .rev()
            .find_map(|e| match &e.body {
                gruntas_harness::protocol::LogBody::TurnStarted {
                    permission_mode, ..
                } => Some(*permission_mode),
                _ => None,
            })
            .filter(|m| *m != PermissionMode::Default)
    }

    /// `id` kept as delegated from this connection, the oldest let go past
    /// `DELEGATED_KEPT`.
    fn started(id: &str) {
        let mut started = DELEGATED.lock().unwrap_or_else(|e| e.into_inner());
        if started.len() >= DELEGATED_KEPT {
            started.remove(0);
        }
        started.push((id.to_string(), Instant::now()));
    }

    /// gruntas_run (FL25): `command` placed as a task is, run with no agent
    /// and no model against this working tree's state, and waited for as
    /// gruntas_collect waits: the answer inline when it ends within the
    /// wait, else its task_id, which gruntas_collect takes.
    pub fn run(args: &Value, progress: Option<&mut dyn FnMut(f64, u64, String)>) -> Outcome {
        let a: RunArgs = arguments(
            args,
            "gruntas_run takes a command, and optionally host, needs, artifacts and wait_seconds",
        )?;
        let command = a.command.trim().to_string();
        if command.is_empty() {
            return Err(fail(
                "bad_arguments",
                "gruntas_run needs a command: the shell line to run, such as `cargo test`",
            ));
        }
        if command.len() > gruntas_client::host_command::MAX_PROMPT {
            return Err(fail(
                "bad_arguments",
                format!(
                    "the command is {} bytes, more than a machine takes ({})",
                    command.len(),
                    gruntas_client::host_command::MAX_PROMPT
                ),
            ));
        }
        let host = match a.host.trim() {
            "" => None,
            h => match HostPin::parse(h)
                .map_err(|e| fail("bad_arguments", format!("invalid host: {e}")))?
            {
                HostPin::Cluster { .. } => {
                    return Err(fail(
                        "bad_arguments",
                        "gruntas_run runs on your own machines: name one, or any, any:macos, any:linux or any:windows",
                    ));
                }
                pin => Some(pin),
            },
        };
        let needs: Vec<String> = a
            .needs
            .iter()
            .map(|n| n.trim().to_ascii_lowercase())
            .filter(|n| !n.is_empty())
            .collect();
        if let Some(why) = gruntas_harness::features::unknown(&needs) {
            return Err(fail("bad_arguments", format!("invalid needs: {why}")));
        }
        let artifacts: Vec<String> = a.artifacts.iter().map(|g| g.trim().to_string()).collect();
        gruntas_harness::sync::exec::check_artifacts(&artifacts)
            .map_err(|why| fail("bad_arguments", format!("invalid artifacts: {why}")))?;
        let placer = crate::cli::placer().ok_or_else(no_sync)?;
        let cwd = std::env::current_dir().map_err(|e| {
            fail(
                "no_working_directory",
                format!("the working directory is not readable: {e}"),
            )
        })?;
        let description: String = format!("run: {}", command.lines().next().unwrap_or_default())
            .chars()
            .take(80)
            .collect();
        let spec = gruntas_harness::sync::placement::TaskSpec {
            description,
            prompt: command,
            cwd,
            host,
            model: Default::default(),
            budget: Default::default(),
            permission_mode: None,
            session_mode: None,
            store: None,
            sending_session: None,
            strict: false,
            needs,
            job: None,
            exec: Some(placement::Exec { artifacts }),
        };
        let h = placer.start(spec, gruntas_harness::sync::placement::Here::Worktree);
        started(&h.id);
        {
            let mut runs = RUNS.lock().unwrap_or_else(|e| e.into_inner());
            if runs.len() >= DELEGATED_KEPT {
                runs.remove(0);
            }
            runs.push(h.id.clone());
        }
        collect(
            &json!({ "task_id": h.id, "wait_seconds": a.wait_seconds }),
            progress,
        )
    }

    /// A finished command's answer (FL25): the result line, how it ended
    /// and its output's last lines, and the artifacts copied back.
    fn ran_answer(
        h: &Handle,
        o: &placement::Outcome,
        took: Duration,
        whose: &str,
        lead: &str,
    ) -> (String, Value) {
        let clean = |s: &str| {
            s.chars()
                .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
                .collect::<String>()
        };
        let summary = clean(&o.summary);
        let mut text = format!("{}\n{lead}{summary}", placement::ran_line(o, took));
        if !o.applied.is_empty() {
            text.push_str(&format!(
                "\n\nCopied back into this working tree: {}",
                clean(&o.applied.join(", "))
            ));
        }
        if let Some(r) = &o.rerun {
            text.push_str(&format!("\n{}.", clean(r)));
        }
        let output = summary.split_once('\n').map_or("", |(_, rest)| rest);
        let mut data = json!({ "status": "done", "task_id": h.id, "machine": o.machine, "owner": whose, "exit_code": gruntas_harness::sync::exec::exit_code(&summary), "ended": summary.lines().next().unwrap_or_default(), "output": output, "artifacts": o.applied, "wall_seconds": took.as_secs() });
        if let Some(peak) = o.peak_memory_bytes {
            data["peak_memory_bytes"] = json!(peak);
        }
        // The name the machine joined with, beside its handle (A20).
        if let Some(chain) = &o.chain_name {
            data["chain_name"] = json!(chain);
        }
        if let Some(rerun) = &o.rerun {
            data["rerun"] = json!(rerun);
        }
        (text, data)
    }

    /// How long a collect waits: `WAIT` untold, never more than `WAIT_MOST`.
    fn how_long(asked: Option<u64>) -> Duration {
        Duration::from_secs(asked.unwrap_or(WAIT).min(WAIT_MOST))
    }

    /// `0m40s`, `4m12s`.
    fn minutes(d: Duration) -> String {
        let s = d.as_secs();
        format!("{}m{:02}s", s / 60, s % 60)
    }

    /// Up to `most` for the task, `wait`ed on a slice of `every` at a
    /// time; after each slice it is still going, `tick` is told how long
    /// this has waited and where the task is.
    fn waiting(
        most: Duration,
        every: Duration,
        mut wait: impl FnMut(Duration) -> Result<Progress, Failure>,
        mut tick: impl FnMut(Duration, &Progress),
    ) -> Result<Progress, Failure> {
        let start = Instant::now();
        loop {
            let left = most.saturating_sub(start.elapsed());
            let p = wait(left.min(every))?;
            // Done, or placed here: nothing more comes of waiting.
            if matches!(p, Progress::Done(_) | Progress::Here { .. }) || start.elapsed() >= most {
                return Ok(p);
            }
            tick(start.elapsed(), &p);
        }
    }

    /// The newest task this connection delegated that has not finished,
    /// for a collect that names none.
    fn newest_unfinished(
        started: &[(String, Instant)],
        unfinished: impl Fn(&str) -> bool,
    ) -> Option<String> {
        started
            .iter()
            .rev()
            .map(|(id, _)| id)
            .find(|id| unfinished(id))
            .cloned()
    }

    pub fn collect(
        args: &Value,
        mut progress: Option<&mut dyn FnMut(f64, u64, String)>,
    ) -> Outcome {
        let a: CollectArgs = arguments(
            args,
            "gruntas_collect takes a task_id, and optionally wait_seconds",
        )?;
        let none_running = || {
            fail(
                "bad_arguments",
                "gruntas_collect needs a task_id: no task delegated from this connection is still running. Pass the task_id gruntas_delegate returned.",
            )
        };
        let (id, picked) = match a.task_id.trim() {
            "" => {
                let placer = crate::cli::placer().ok_or_else(none_running)?;
                let started = DELEGATED.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let unfinished = |id: &str| {
                    handle(id).is_ok_and(|h| {
                        matches!(
                            placer.wait(&h, Duration::ZERO),
                            Ok(Progress::Placing
                                | Progress::Waiting { .. }
                                | Progress::Running { .. })
                        )
                    })
                };
                (
                    newest_unfinished(&started, unfinished).ok_or_else(none_running)?,
                    true,
                )
            }
            id => (id.to_string(), false),
        };
        let h = handle(&id)?;
        let unknown = || {
            fail(
                "unknown_task",
                Failure::Unknown(h.id.clone()).to_string()
                    + " Tasks live in the gruntas-mcp process that started them, so a restart forgets them (the child keeps running on its machine, and its work stays in that machine's worktree).",
            )
        };
        // Not one of this process's: a backlog task (FL19), read or cancelled
        // there.
        let ours = crate::cli::placer()
            .is_some_and(|p| !matches!(p.wait(&h, Duration::ZERO), Err(Failure::Unknown(_))));
        if !ours {
            if a.cancel {
                let said =
                    crate::cli::backlog::here(|ctx| crate::cli::backlog::cancel_task(ctx, &h.id))
                        .map_err(|_| unknown())?;
                return Ok((said, json!({ "status": "canceled", "task_id": h.id })));
            }
            return crate::cli::backlog::here(|ctx| crate::cli::backlog::find(ctx, &h.id))
                .map(|t| backlog_answer(&t))
                .ok_or_else(unknown);
        }
        let placer = crate::cli::placer().ok_or_else(unknown)?;
        if a.cancel {
            placer.cancel(&h);
            return Ok((
                format!(
                    "Task {} is cancelled: a child that started is stopped, and its result is not landed.",
                    h.id
                ),
                json!({ "status": "canceled", "task_id": h.id }),
            ));
        }
        let most = how_long(a.wait_seconds);
        let since = DELEGATED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(i, _)| *i == h.id)
            .map(|(_, at)| *at);
        let begun = Instant::now();
        let tick = |waited: Duration, p: &Progress| {
            let Some(say) = progress.as_mut() else { return };
            let age = minutes(since.unwrap_or(begun).elapsed());
            let message = match p {
                Progress::Running { machine, .. } => format!(
                    "running on {}, {age}",
                    machine
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect::<String>()
                ),
                Progress::Waiting { why } => format!(
                    "waiting for room: {}, {age}",
                    why.chars().filter(|c| !c.is_control()).collect::<String>()
                ),
                _ => format!("being placed, {age}"),
            };
            say(waited.as_millis() as f64 / 1000.0, most.as_secs(), message);
        };
        // From its start to its end, as the placer kept it (FL05).
        let took = || {
            placer
                .took(&h)
                .unwrap_or_else(|| since.unwrap_or(begun).elapsed())
        };
        let progress = waiting(most, PROGRESS_EVERY, |slice| placer.wait(&h, slice), tick)
            .map_err(|f| match f {
                Failure::Unknown(_) => unknown(),
                // Picked here, so the failure says which task it was.
                f if picked => fail(
                    "task_failed",
                    format!(
                        "{}\nTask {} (the newest you delegated that had not finished): {f}",
                        placement::failed_line(&f, took()),
                        h.id
                    ),
                ),
                f => fail(
                    "task_failed",
                    format!("{}\n{f}", placement::failed_line(&f, took())),
                ),
            })?;
        // Whose machine it ran on (R-CLU-21): "you", or the teammate's name.
        let placed = placer.whose(&h);
        let owner = placed.as_ref().map(|(o, _)| o.clone());
        let whose = owner.as_deref().unwrap_or("you");
        // A teammate's machine new to the person's 30-day set (R-CLU-23).
        let notice = placer
            .notice(&h)
            .map(|n| {
                format!(
                    "\n{}",
                    n.chars().filter(|c| !c.is_control()).collect::<String>()
                )
            })
            .unwrap_or_default();
        let lead = if picked {
            format!(
                "No task_id given: waited for task {}, the newest you delegated that had not finished.\n",
                h.id
            )
        } else {
            String::new()
        };
        let answer: Outcome = match progress {
            Progress::Done(o)
                if RUNS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&h.id) =>
            {
                Ok(ran_answer(&h, &o, took(), whose, &lead))
            }
            Progress::Done(o) => {
                let took = took();
                // The line first (FL05), then which task was picked.
                let mut text = format!(
                    "{}\n{lead}\n{}",
                    placement::done_line(&o, took),
                    placement::told(&o)
                );
                if let Some((teammate, cluster)) = &placed {
                    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
                    text.push_str(&format!(
                        "\n{} is {}'s machine, in {}, shared with you.",
                        clean(&o.machine),
                        clean(teammate),
                        clean(cluster)
                    ));
                }
                text.push_str(&notice);
                let u = o.usage;
                let usage = json!({ "input_tokens": u.input_tokens, "output_tokens": u.output_tokens, "cache_read_tokens": u.cache_read_tokens, "cache_write_tokens": u.cache_write_tokens, "reasoning_tokens": u.reasoning_tokens });
                let mut data = json!({ "status": "done", "task_id": h.id, "machine": o.machine, "owner": whose, "summary": o.summary, "applied": o.applied, "kept": o.kept, "denied": o.denied, "usage": usage, "wall_seconds": took.as_secs(), "tokens": u.total(), "account": o.account });
                if let Some(peak) = o.peak_memory_bytes {
                    data["peak_memory_bytes"] = json!(peak);
                }
                // The name the machine joined with, beside its handle (A20).
                if let Some(chain) = &o.chain_name {
                    data["chain_name"] = json!(chain);
                }
                if let Some(rerun) = &o.rerun {
                    data["rerun"] = json!(rerun);
                }
                Ok((text, data))
            }
            Progress::Running {
                machine,
                chain_name,
                why,
                ..
            } => {
                let mut data = json!({ "status": "running", "task_id": h.id, "machine": machine, "owner": whose });
                // The name the machine joined with, beside its handle (A20).
                if let Some(chain) = &chain_name {
                    data["chain_name"] = json!(chain);
                }
                Ok((
                    format!(
                        "Task {} is still running on {machine} ({why}). Call gruntas_collect again to keep waiting.{notice}",
                        h.id
                    ),
                    data,
                ))
            }
            Progress::Waiting { why } => Ok((
                format!(
                    "Task {} is waiting for room: {why}. It is placed as soon as a machine has room, and runs here anyway after {} of waiting. Call gruntas_collect again to keep waiting.{notice}",
                    h.id,
                    minutes(placement::MAX_WAIT)
                ),
                json!({ "status": "waiting", "task_id": h.id, "waiting_for": why }),
            )),
            Progress::Placing | Progress::Here { .. } => Ok((
                format!(
                    "Task {} is still running: it is still being placed. Call gruntas_collect again to keep waiting.{notice}",
                    h.id
                ),
                json!({ "status": "running", "task_id": h.id }),
            )),
        };
        answer.map(|(text, data)| {
            if data["status"] == "done" {
                (text, data)
            } else {
                (lead + &text, data)
            }
        })
    }

    pub fn machines() -> Outcome {
        let data = crate::cli::machines().map_err(|why| fail("machines_unavailable", why))?;
        Ok((
            serde_json::to_string_pretty(&data).unwrap_or_default(),
            data,
        ))
    }

    /// gruntas_clusters (the clusters spec, R-CLU-21): `gruntas cluster
    /// --json`, or with `cluster`, `gruntas cluster show <cluster> --json`.
    pub fn clusters(args: &Value) -> Outcome {
        let cluster = match args.get("cluster") {
            None | Some(Value::Null) => None,
            Some(Value::String(c)) => Some(c.clone()),
            Some(_) => {
                return Err(fail(
                    "bad_arguments",
                    "cluster is a string: default, or a named cluster",
                ));
            }
        };
        let data = crate::cli::clusters(cluster.as_deref())
            .map_err(|why| fail("clusters_unavailable", why))?;
        Ok((
            serde_json::to_string_pretty(&data).unwrap_or_default(),
            data,
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// FL04: 540 s untold, 1500 taken, more clamped to 1500.
        #[test]
        fn fl04_collect_waits_540_untold_and_1500_at_most() {
            assert_eq!(how_long(None), Duration::from_secs(540));
            assert_eq!(how_long(Some(1500)), Duration::from_secs(1500));
            assert_eq!(how_long(Some(1501)), Duration::from_secs(1500));
            assert_eq!(how_long(Some(0)), Duration::ZERO);
        }

        /// FL04: a long wait is told how it goes after every slice the task
        /// is still going, and not after the last; a task placed here or finished ends it.
        #[test]
        fn fl04_a_long_wait_ticks_each_slice_and_stops_when_done() {
            let running = || Progress::Running {
                machine: "mac-mini".into(),
                chain_name: None,
                child: "c".into(),
                why: "w".into(),
            };
            // How many slices fit depends on how far each sleep overshoots
            // (a busy macOS runner's 10 ms sleep has taken over 50), so this
            // holds to what does not: a tick after every slice but the last,
            // no slice longer than `every`, and no end before `most`. `most`
            // is forty slices, so even a sleep that overshoots by hundreds
            // of milliseconds leaves room for the first tick.
            let (most, every) = (Duration::from_millis(400), Duration::from_millis(10));
            let (mut slices, mut ticks) = (Vec::new(), Vec::new());
            let start = Instant::now();
            let p = waiting(
                most,
                every,
                |s| {
                    slices.push(s);
                    std::thread::sleep(s);
                    Ok(running())
                },
                |waited, _| ticks.push(waited),
            )
            .unwrap();
            assert_eq!(p, running());
            assert!(start.elapsed() >= most);
            assert!(
                !ticks.is_empty() && ticks.len() == slices.len() - 1,
                "{slices:?} {ticks:?}"
            );
            assert!(slices.iter().all(|s| *s <= every), "{slices:?}");
            assert!(
                ticks.windows(2).all(|w| w[0] < w[1]) && ticks.iter().all(|t| *t < most),
                "{ticks:?}"
            );
            let mut ticks = 0;
            let mut calls = 0;
            let p = waiting(
                Duration::from_secs(60),
                Duration::from_millis(1),
                |_| {
                    calls += 1;
                    Ok(if calls < 3 {
                        Progress::Placing
                    } else {
                        Progress::Here { why: "here".into() }
                    })
                },
                |_, _| ticks += 1,
            )
            .unwrap();
            assert!(matches!(p, Progress::Here { .. }));
            assert_eq!((calls, ticks), (3, 2));
            // 0 only asks where it is.
            let mut asked = Vec::new();
            waiting(
                Duration::ZERO,
                PROGRESS_EVERY,
                |s| {
                    asked.push(s);
                    Ok(Progress::Placing)
                },
                |_, _| panic!("no tick"),
            )
            .unwrap();
            assert_eq!(asked, [Duration::ZERO]);
        }

        /// FL04: without a task_id, the newest delegated task still going.
        #[test]
        fn fl04_collect_without_a_task_id_picks_the_newest_unfinished() {
            let now = Instant::now();
            let started = vec![
                ("a".to_string(), now),
                ("b".to_string(), now),
                ("c".to_string(), now),
            ];
            assert_eq!(
                newest_unfinished(&started, |id| id != "c").as_deref(),
                Some("b")
            );
            assert_eq!(newest_unfinished(&started, |_| true).as_deref(), Some("c"));
            assert_eq!(newest_unfinished(&started, |_| false), None);
            assert_eq!(newest_unfinished(&[], |_| true), None);
            assert_eq!(minutes(Duration::from_secs(252)), "4m12s");
        }
    }
}
#[cfg(all(feature = "harness", unix))]
use delegation::{backlog, clusters, collect, delegate, machines, run};

/// How long gruntas_invite waits for the code to be shown.
#[cfg(all(feature = "harness", unix))]
const INVITE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// gruntas_invite (the clusters spec, R-CLU-21): a code for someone to join
/// the workspace's people list, for the agent to pass on. Only in a session
/// a person attends, and only an admin's (`gruntas workspace invite`
/// refuses anyone else before a code is drawn). The pairing goes on in
/// this server for its ten minutes after the code is returned.
#[cfg(all(feature = "harness", unix))]
fn invite(env: &dyn Fn(&str) -> String, args: &Value) -> Outcome {
    let who = args
        .get("email")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            fail(
                "bad_argument",
                "gruntas_invite needs the email (or a member's name) of the person to invite",
            )
        })?;
    let attended = this_session(env)
        .is_some_and(|r| r.attendance != Some(gruntas_client::protocol::Attendance::Unattended));
    if !attended {
        return Err(fail(
            "unattended",
            "gruntas_invite works only in a session someone is attending — ask the person to run: gruntas workspace invite <email>",
        ));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    crate::cli::invite_for_agent(who.trim().to_owned(), tx);
    match rx.recv_timeout(INVITE_WAIT) {
        Ok(Ok(line)) => Ok((
            format!(
                "{line}\nPass the code on to them; it lapses in 10 minutes. This session must stay open until they join."
            ),
            json!({ "message": line }),
        )),
        Ok(Err(why)) => Err(fail("invite_refused", why)),
        Err(_) => Err(fail(
            "invite_failed",
            "no code came back from `gruntas workspace invite` in time",
        )),
    }
}

/// gruntas_session_info (D2): the registration of the Claude Code or Codex
/// session this server runs in, as its plugin's SessionStart hook gave it to
/// the daemon. The harness starts its MCP servers itself, so the session is
/// the one whose harness process is this process's parent, or the first
/// process past the launchers between them: the plugin starts it through
/// `npx` (D1), which puts a node or a shell between. Nothing past that first
/// non-launcher counts, so a session started inside another one's shell is
/// never told it is the outer one.
#[cfg(all(feature = "harness", unix))]
mod session {
    use super::*;
    use gruntas_client::status::TaskState;
    use gruntas_harness::daemon::registry::Registry;

    /// Further up than any launcher chain goes: a loop in a racing process
    /// table ends here.
    const DEPTH: usize = 16;

    /// What may sit between a harness and the server it starts.
    const LAUNCHERS: [&str; 8] = ["node", "npx", "npm", "sh", "bash", "dash", "zsh", "env"];

    /// Whether a process of `name` is a launcher: one of `LAUNCHERS`, `npm
    /// exec …` as npx names itself, or `node-MainThread`, as Node names the
    /// process npx starts the server's shim in.
    fn launcher(name: &str) -> bool {
        LAUNCHERS.contains(&name) || name.starts_with("npm ") || name == "node-MainThread"
    }

    /// The registrations naming the harness process that started this
    /// server (more than one for a Codex app-server running several
    /// threads, or a session that ended without its SessionEnd hook), and
    /// the processes looked at.
    fn mine(registry: &Registry) -> (Vec<&gruntas_harness::protocol::Registration>, Vec<u32>) {
        let line = starters(std::process::id(), parent, |pid| {
            name(pid).is_some_and(|n| launcher(&n))
        });
        let found = line
            .iter()
            .map(|pid| {
                registry
                    .sessions()
                    .filter(|r| r.harness_pid == Some(*pid))
                    .collect::<Vec<_>>()
            })
            .find(|m| !m.is_empty())
            .unwrap_or_default();
        (found, line)
    }

    /// The registration of the session this server runs in, when exactly
    /// one names its harness process: what a steer says it came from.
    pub fn this_session(
        env: &dyn Fn(&str) -> String,
    ) -> Option<gruntas_harness::protocol::Registration> {
        let registry = Registry::load(&gruntas_harness::daemon::dir(env).ok()?);
        match mine(&registry).0[..] {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The registered session whose harness is any ancestor of this
    /// process, a few levels up at most, whatever runs between (a shell,
    /// `script`, `sudo`): `gruntas decide` run from an agent's session is
    /// that agent's answer, on a pseudo-terminal or not (lists-and-decisions
    /// D9). The nearest such harness wins.
    pub fn enclosing_session(
        env: &dyn Fn(&str) -> String,
    ) -> Option<gruntas_harness::protocol::Registration> {
        let registry = Registry::load(&gruntas_harness::daemon::dir(env).ok()?);
        let line = starters(std::process::id(), parent, |_| true);
        line.iter().find_map(|pid| {
            registry
                .sessions()
                .find(|r| r.harness_pid == Some(*pid))
                .cloned()
        })
    }

    /// Every registered session whose harness is an ancestor of this
    /// process, nearest first: who started a command (`cli::origin`,
    /// R-ONB-30) takes the most restricted of them.
    pub fn enclosing_sessions(
        env: &dyn Fn(&str) -> String,
    ) -> Vec<gruntas_harness::protocol::Registration> {
        let Ok(dir) = gruntas_harness::daemon::dir(env) else {
            return Vec::new();
        };
        // Read quietly: a command's output is not the place to say the
        // daemon's file did not read.
        let registry = Registry::read(&dir);
        let line = starters(std::process::id(), parent, |_| true);
        line.iter()
            .flat_map(|pid| {
                registry
                    .sessions()
                    .filter(move |r| r.harness_pid == Some(*pid))
            })
            .cloned()
            .collect()
    }

    pub fn session_info(env: &dyn Fn(&str) -> String) -> Outcome {
        let dir = gruntas_harness::daemon::dir(env).map_err(|why| fail("no_daemon_dir", why))?;
        let registry = Registry::load(&dir);
        let (found, line) = mine(&registry);
        let Some((r, others)) = found.split_first() else {
            let pids = line
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Ok((
                format!(
                    "This session is not registered with gruntas: no registration names the process that started this MCP server (checked: {pids}). The gruntas plugin's SessionStart hook registers a Claude Code or Codex session as it starts; a session started before the plugin was installed, or while `gruntas` was not on the PATH, is not registered."
                ),
                json!({ "registered": false }),
            ));
        };
        // Strings a hook was given, read by a model: a newline in one must
        // not read as a field of its own.
        let clean = |s: &str| {
            if s.chars().any(char::is_control) {
                format!("{s:?}")
            } else {
                s.to_string()
            }
        };
        let word = |v: Value| v.as_str().unwrap_or_default().to_string();
        let attendance = r
            .attendance
            .map_or_else(|| "attended".into(), |a| word(json!(a)));
        let mut lines = vec![
            format!("session: {}", clean(&r.session_id)),
            format!("harness: {}", word(json!(r.harness))),
        ];
        for (k, v) in [
            ("harness process", r.harness_pid.map(|p| p.to_string())),
            ("account (config home)", r.config_home.clone()),
            ("working directory", r.cwd.clone()),
            ("repository", r.repository.clone()),
            ("transcript", r.transcript_path.clone()),
        ] {
            if let Some(v) = v {
                lines.push(format!("{k}: {}", clean(&v)));
            }
        }
        lines.push(format!("attendance: {attendance}"));
        let mut structured = json!({ "registered": true, "registration": r });
        if !others.is_empty() {
            let ids: Vec<&str> = others.iter().map(|o| o.session_id.as_str()).collect();
            lines.push(format!("also registered by the same harness process, one of which may have ended without its SessionEnd hook: {}", ids.iter().map(|i| clean(i)).collect::<Vec<_>>().join(", ")));
            structured["alsoRegistered"] = json!(ids);
        }
        Ok((lines.join("\n"), structured))
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct ReportArgs {
        state: Option<String>,
        summary: String,
        phase: Option<String>,
        blocked_on: Option<String>,
        pr: Option<String>,
        next: Option<String>,
    }

    /// An A2A TaskState as a model writes it: `working`, `input-required`,
    /// or ProtoJSON's `TASK_STATE_INPUT_REQUIRED`.
    pub(super) fn task_state(word: &str) -> Option<TaskState> {
        let w = word.trim().to_ascii_uppercase().replace(['-', ' '], "_");
        let w = w.strip_prefix("TASK_STATE_").unwrap_or(&w);
        serde_json::from_value(json!(format!("TASK_STATE_{w}")))
            .ok()
            .filter(|s| *s != TaskState::Unspecified)
    }

    /// `TASK_STATE_INPUT_REQUIRED` as `input-required`.
    pub(super) fn state_word(s: TaskState) -> String {
        let v = json!(s);
        v.as_str()
            .unwrap_or_default()
            .trim_start_matches("TASK_STATE_")
            .to_ascii_lowercase()
            .replace('_', "-")
    }

    /// The registration of the session this server runs in: refused when
    /// none names its harness process (`so` saying what it then lacks), or
    /// more than one does.
    pub fn registered(
        env: &dyn Fn(&str) -> String,
        so: &str,
    ) -> Result<gruntas_harness::protocol::Registration, Error> {
        let dir = gruntas_harness::daemon::dir(env).map_err(|why| fail("no_daemon_dir", why))?;
        let registry = Registry::load(&dir);
        let (found, _) = mine(&registry);
        match found.as_slice() {
            [] => Err(fail(
                "not_registered",
                format!(
                    "this session is not registered with gruntas, so {so}: the gruntas plugin's SessionStart hook registers a Claude Code or Codex session as it starts"
                ),
            )),
            [r] => Ok((*r).clone()),
            // Never a guess: a report on another session's Task misleads
            // whoever reads it.
            many => Err(fail(
                "ambiguous_session",
                format!(
                    "{} sessions are registered for the process that started this MCP server (a Codex app-server running several threads, or a session ended without its SessionEnd hook), so gruntas cannot tell which one is calling: one that has ended without its SessionEnd hook goes when its harness process does",
                    many.len()
                ),
            )),
        }
    }

    /// gruntas_report (SL03, D2): the calling session's agent reports its
    /// status to its machine's daemon, which keeps it as the session's A2A
    /// Task (agent provenance, the last `status::MAX_HISTORY` reports) and
    /// answers it as it now stands.
    pub fn report(env: &dyn Fn(&str) -> String, version: &str, args: &Value) -> Outcome {
        let a: ReportArgs = arguments(
            args,
            "gruntas_report takes a summary, and optionally state, phase, blocked_on, pr and next, all strings",
        )?;
        let summary = a.summary.trim();
        if summary.is_empty() {
            return Err(fail(
                "bad_arguments",
                "gruntas_report needs a summary: one line on where the work stands",
            ));
        }
        let state = match a.state.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(w) => Some(task_state(w).ok_or_else(|| fail("bad_arguments", format!("`{}` is not an A2A task state: say working, input-required, auth-required, completed, failed, canceled, rejected or submitted", w.escape_debug())))?),
        };
        if let Some(pr) = a.pr.as_deref().map(str::trim).filter(|p| !p.is_empty())
            && (!gruntas_harness::daemon::registry::is_web_link(pr)
                || pr.chars().count() > gruntas_harness::daemon::registry::PR_MOST)
        {
            return Err(fail(
                "bad_arguments",
                format!(
                    "pr is the pull request's URL: an http or https link of at most {} characters",
                    gruntas_harness::daemon::registry::PR_MOST
                ),
            ));
        }
        let r = registered(env, "it has no status to report to")?;
        let socket =
            gruntas_harness::daemon::socket(env).map_err(|why| fail("no_daemon_dir", why))?;
        let report = gruntas_client::status::Report {
            state,
            phase: a.phase,
            blocked_on: a.blocked_on,
            pr: a.pr,
            next: a.next,
            timestamp: String::new(),
        };
        let activity = gruntas_harness::protocol::Activity::Report {
            session_id: r.session_id.clone(),
            summary: summary.to_string(),
            report,
        };
        let cwd = r.cwd.clone().unwrap_or_else(|| "/".into());
        let answer =
            gruntas_harness::hook::send(&socket, &cwd, version, activity).map_err(|why| {
                fail(
                    "report_not_taken",
                    format!("the gruntas daemon did not take the report: {why}"),
                )
            })?;
        let task = answer.task.ok_or_else(|| fail("report_not_taken", "the gruntas daemon took the report but answered no status (a gruntas too old to keep one)"))?;
        let clean = |s: &str| {
            if s.chars().any(char::is_control) {
                format!("{s:?}")
            } else {
                s.to_string()
            }
        };
        let g = &task.metadata.gruntas;
        let mut lines = vec![format!(
            "Reported. Session {}: {} — {}",
            clean(&task.id),
            state_word(task.status.state),
            clean(
                &task
                    .status
                    .message
                    .as_ref()
                    .map(|m| m.summary())
                    .unwrap_or_default()
            )
        )];
        for (k, v) in [("phase", g.phase.as_ref()), ("pull request", g.pr.as_ref())] {
            if let Some(v) = v {
                lines.push(format!("{k}: {}", clean(&v.value)));
            }
        }
        lines.push(format!(
            "{} report(s) kept, the last {} at most.",
            task.history.len(),
            gruntas_client::status::MAX_HISTORY
        ));
        let mut structured = json!({ "task": task });
        // Waiting on the person with no decision open (lists-and-decisions
        // R-DEC-7): the report stands, and the agent is pointed at a
        // question the person can answer from any device.
        let asking = || {
            gruntas_harness::daemon::dir(env)
                .ok()
                .and_then(|d| {
                    gruntas_harness::daemon::lists::Store::read(&d, jiff::Timestamp::now()).ok()
                })
                .is_some_and(|s| s.asking(&r.session_id))
        };
        if state == Some(TaskState::InputRequired) && !asking() {
            lines.push(ASK_HINT.to_string());
            structured["hint"] = json!(ASK_HINT);
        }
        Ok((lines.join("\n"), structured))
    }

    /// What an input-required report with no decision open adds (R-DEC-7).
    pub const ASK_HINT: &str = "If you are waiting on the person's call, ask it with gruntas_ask on your list (gruntas_list makes one), so it can be answered from any of their devices, even after this session ends; then wait with gruntas_decisions.";

    /// The processes that could have started `pid`, nearest first: its
    /// parent, and past it only while the one reached is a launcher. Never
    /// pid 1, which is everyone's.
    pub(super) fn starters(
        pid: u32,
        parent: impl Fn(u32) -> Option<u32>,
        launcher: impl Fn(u32) -> bool,
    ) -> Vec<u32> {
        let mut line = Vec::new();
        let mut at = pid;
        while line.len() < DEPTH {
            let Some(p) = parent(at).filter(|p| *p > 1 && *p != pid && !line.contains(p)) else {
                break;
            };
            line.push(p);
            if !launcher(p) {
                break;
            }
            at = p;
        }
        line
    }

    #[cfg(target_os = "linux")]
    fn parent(pid: u32) -> Option<u32> {
        // `pid (comm) state ppid …`; comm may hold spaces and parentheses,
        // so the fields are counted from the last `)`.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    }

    #[cfg(target_os = "linux")]
    fn name(pid: u32) -> Option<String> {
        Some(
            std::fs::read_to_string(format!("/proc/{pid}/comm"))
                .ok()?
                .trim_end()
                .to_string(),
        )
    }

    /// `struct kinfo_proc` from `sysctl(KERN_PROC_PID)`, not from `ps`: ps
    /// is setuid, and Seatbelt, which harnesses sandbox their commands in
    /// (gruntas too), runs no setuid program, so an attended agent's session
    /// went unfound and read as unattended.
    #[cfg(target_os = "macos")]
    mod kinfo {
        /// `struct kinfo_proc`, which libc does not have, the same on both
        /// of macOS's architectures (LP64, natural alignment): its size,
        /// and where `kp_proc.p_pid`, `kp_proc.p_comm` (MAXCOMLEN + 1
        /// bytes) and `kp_eproc.e_ppid` sit in it.
        const SIZE: usize = 648;
        const PID: usize = 40;
        const COMM: std::ops::Range<usize> = 243..260;
        const PPID: usize = 560;

        fn int(buf: &[u8; SIZE], at: usize) -> Option<u32> {
            u32::try_from(i32::from_ne_bytes(buf[at..at + 4].try_into().ok()?)).ok()
        }

        /// None for a process that is gone, or a record that is not the
        /// layout above: its own pid must read back where `PID` says.
        fn read(pid: u32) -> Option<[u8; SIZE]> {
            let mut mib = [
                libc::CTL_KERN,
                libc::KERN_PROC,
                libc::KERN_PROC_PID,
                libc::c_int::try_from(pid).ok()?,
            ];
            let mut buf = [0u8; SIZE];
            let mut size: libc::size_t = SIZE;
            // SAFETY: `mib` holds the four integers named, `buf` is valid
            // for `size` bytes, and the call writes at most that many.
            let ok = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    4,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            } == 0;
            (ok && size == SIZE && int(&buf, PID) == Some(pid)).then_some(buf)
        }

        pub(super) fn parent(pid: u32) -> Option<u32> {
            int(&read(pid)?, PPID)
        }

        /// The executable's name, cut to 16 bytes, as Linux's comm is.
        pub(super) fn name(pid: u32) -> Option<String> {
            let buf = read(pid)?;
            let comm = &buf[COMM];
            let end = comm.iter().position(|b| *b == 0).unwrap_or(comm.len());
            Some(String::from_utf8_lossy(&comm[..end]).into_owned()).filter(|n| !n.is_empty())
        }
    }

    #[cfg(target_os = "macos")]
    use kinfo::{name, parent};

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn ps(pid: u32, field: &str) -> Option<String> {
        let out = std::process::Command::new("ps")
            .args(["-o", field, "-p", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn parent(pid: u32) -> Option<u32> {
        ps(pid, "ppid=")?.parse().ok()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn name(pid: u32) -> Option<String> {
        // A path there: the command's own name is its last part.
        ps(pid, "comm=").map(|c| c.rsplit('/').next().unwrap_or_default().to_string())
    }

    #[cfg(test)]
    mod tests {
        use super::starters;

        /// 10 ← 20 (npx) ← 30 (sh) ← 40 (claude) ← 50 (bash) ← 60 (claude) ← 1.
        fn table(pid: u32) -> Option<u32> {
            Some(match pid {
                10 => 20,
                20 => 30,
                30 => 40,
                40 => 50,
                50 => 60,
                60 => 1,
                _ => return None,
            })
        }

        #[test]
        fn sl03_a_state_reads_as_a_model_writes_it() {
            use super::{TaskState, state_word, task_state};
            for w in ["working", "WORKING", "TASK_STATE_WORKING", " Working "] {
                assert_eq!(task_state(w), Some(TaskState::Working), "{w}");
            }
            assert_eq!(task_state("input-required"), Some(TaskState::InputRequired));
            assert_eq!(task_state("input required"), Some(TaskState::InputRequired));
            for w in ["unspecified", "TASK_STATE_UNSPECIFIED", "stalled", ""] {
                assert_eq!(task_state(w), None, "{w}");
            }
            assert_eq!(state_word(TaskState::AuthRequired), "auth-required");
        }

        #[test]
        fn kt04_the_starters_run_through_launchers_to_the_harness_and_stop_there() {
            let launcher = |p: u32| [20, 30, 50].contains(&p);
            assert_eq!(
                starters(10, table, launcher),
                [20, 30, 40],
                "past npx and sh to the harness, never into the session around it"
            );
            assert_eq!(
                starters(10, table, |_| false),
                [20],
                "a harness that starts the server itself"
            );
            assert_eq!(
                starters(10, table, |_| true),
                [20, 30, 40, 50, 60],
                "never pid 1"
            );
            assert_eq!(starters(10, |p| Some(p + 1), |_| true).len(), super::DEPTH);
            assert_eq!(
                starters(std::process::id(), super::parent, |_| false),
                [std::os::unix::process::parent_id()]
            );
        }

        /// A10 gap 1: on macOS a process's parent and name come from the
        /// kernel by sysctl, so a sandbox that runs no setuid program (no
        /// `ps`) still finds the session that started the server.
        #[test]
        #[cfg(target_os = "macos")]
        fn a10_macos_reads_parent_and_name_by_sysctl() {
            use super::{name, parent};
            let me = std::process::id();
            assert_eq!(parent(me), Some(std::os::unix::process::parent_id()));
            // The test binary, as it was run: its name is the executable's.
            let exe = std::path::PathBuf::from(std::env::args_os().next().unwrap());
            let file = exe.file_name().unwrap().to_string_lossy();
            assert_eq!(name(me).as_deref(), Some(&file[..file.len().min(16)]));
            assert_eq!((name(1).as_deref(), parent(1)), (Some("launchd"), Some(0)));
            assert_eq!(
                (name(u32::MAX), parent(999_999)),
                (None, None),
                "no such process"
            );
        }

        /// R-T3-3: the Codex plugin's server runs under `codex app-server`
        /// as `npm exec @gruntas/mcp` → `node-MainThread` → gruntas-mcp
        /// (seen live, Codex 0.171), so both are launchers and the walk
        /// reaches Codex; a process merely named like one is not.
        #[test]
        fn r_t3_3_npxs_node_main_thread_is_a_launcher() {
            for n in ["node-MainThread", "npm exec @grunt", "node", "sh"] {
                assert!(super::launcher(n), "{n}");
            }
            for n in ["codex", "claude", "node-other", "gruntas-mcp"] {
                assert!(!super::launcher(n), "{n}");
            }
        }
    }
}

#[cfg(all(feature = "harness", unix))]
pub use session::{enclosing_session, enclosing_sessions};
#[cfg(all(feature = "harness", unix))]
use session::{registered, report, session_info, this_session};

/// The directory the calling session runs in, by its registration: what
/// gruntas_lists and gruntas_projects default their project to (projects
/// D18). None for a client no session registered.
#[cfg(all(feature = "harness", unix))]
fn caller_dir(env: &dyn Fn(&str) -> String) -> Option<PathBuf> {
    this_session(env)?.cwd.map(PathBuf::from)
}

fn tool_schemas() -> Value {
    let slug = "Artifact slug, e.g. art_9f3c2e1a7b04d6c8e5f1a2b3 — or any link carrying it, like https://gruntas.com/a/art_9f3c2e1a7b04d6c8e5f1a2b3.";
    #[cfg_attr(not(all(feature = "harness", unix)), allow(unused_mut))]
    let mut tools = json!([
        {
            "name": "gruntas_push",
            "description": "Upload one or more local files; every file becomes its own artifact with a permalink, grouped under a run when an API key is configured. To improve an artifact you already pushed, pass `revises` (one file only): the result is a new revision appended to its chain, with its own link, and carries `revision` (n, of, chain, head). `revises` must be the chain's current head, which `gruntas_history` gives; when it is not, the call fails naming the head (`head` slug and n, `chain`) — look at the head, then push again with `revises` set to it. Always write `note`, a one-line statement of what changed in this revision; the ledger shows it to everyone who opens the link. Returns both paste-ready forms per artifact: the markdown image embed for GitHub, Linear and Notion, and the bare URL for Slack and Basecamp. Repo, commit, branch and agent are detected automatically. Uploads are public unless `private` says otherwise, and each artifact reports its own `visibility`.",
            "inputSchema": {
                "type": "object",
                "required": ["files"],
                "properties": {
                    "files": { "type": "array", "items": { "type": "string" }, "minItems": 1,
                        "description": "Paths to upload, resolved from the working directory. Must be inside it — paths outside are refused, symlinks included, and credential files are refused even inside it, because an artifact is readable by anyone with the link." },
                    "run": { "type": "string", "description": "Attach to an existing run instead of opening one. Its slug, or any link carrying it." },
                    "revises": { "type": "string", "description": "Make this file the next revision of an existing artifact's chain: the slug of the chain's head, or any link carrying it. It must be the head (`gruntas_history` gives it), exactly one file, and needs an API key of the workspace that owns the chain. A revision takes its chain's visibility, so do not pass `private`." },
                    "note": { "type": "string", "description": "With `revises`: always write one line saying what changed in this revision, e.g. \"Fix the legend colours\". It is recorded in the chain's signed ledger and shown on the card." },
                    "private": { "type": "boolean", "description": "Upload where only this workspace can read it. The image still embeds anywhere — a private artifact's byte URL is itself the authorization — but the card page it links to opens only for a signed-in workspace member, reads as not found to everyone else, and unfurls nowhere. Needs an API key: a keyless upload has no workspace to be private to and is refused rather than published." },
                    "title": { "type": "string", "description": "Title for the run this push opens, e.g. the pull request's." },
                    "pull_request": { "type": "string", "description": "URL of the pull request this work belongs to." },
                    "links": {
                        "type": "array", "maxItems": runctx::MAX_LINKS,
                        "items": {
                            "type": "object", "required": ["url"],
                            "properties": {
                                "url": { "type": "string", "format": "uri", "maxLength": runctx::MAX_LINK_URL, "description": "Absolute http(s) URL. Anything else is refused, not trimmed." },
                                "title": { "type": "string", "maxLength": runctx::MAX_LINK_TITLE, "description": "One line naming the link, shown to a reader instead of the URL, e.g. the issue's own title." },
                                "rel": { "type": "string", "maxLength": runctx::MAX_LINK_REL, "description": format!("What this link is. Pick from {} where one fits: `fixes` for the issue this work closes, `tracks` for the ticket it is filed under, `spec` for what it implements, `discussion` for the thread about it, `source` for what it was derived from, `supersedes` for the run it replaces. Any other word is accepted and stored as given.", runctx::LINK_RELS.join(", ")) }
                            },
                            "additionalProperties": false
                        },
                        "description": "Links this work is about, recorded on the run as `krowk.links` — the issue being fixed, the spec, the discussion. Prefer this over `references` for anything that is a URL."
                    },
                    "references": { "type": "array", "items": { "type": "string" }, "description": "Related identifiers that are not URLs, e.g. a ticket key. A URL belongs in `links`." },
                    "session": { "type": "string", "description": "Override the detected agent session. Recorded on the run." },
                    "repo": { "type": "string", "description": "Override the detected repository." },
                    "commit": { "type": "string", "description": "Override the detected commit." },
                    "agent": { "type": "string", "description": "Override the detected agent name." },
                    "metadata": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Extra key/value metadata recorded on each artifact, e.g. krowk.caption or url.full. Your value wins over a detected one. Metadata is public: anyone with the link can read it." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "gruntas_list_artifacts",
            "description": "List the workspace's artifacts, newest first. Needs an API key: keyless uploads share the anonymous workspace, so there is nothing of one's own to list.",
            "inputSchema": { "type": "object", "properties": {
                "limit": { "type": "integer", "description": "Artifacts per page (1–100, default 50)." },
                "before": { "type": "string", "description": "Start after this artifact slug — the `next` of the last page." }
            }, "additionalProperties": false }
        },
        {
            "name": "gruntas_get_artifact",
            "description": "Look up an artifact already uploaded, by its slug. Returns the same paste-ready forms as a push.",
            "inputSchema": { "type": "object", "required": ["slug"], "properties": { "slug": { "type": "string", "description": slug } }, "additionalProperties": false }
        },
        {
            "name": "gruntas_history",
            "description": "Read the change ledger of an artifact's revisions: one entry per revision of its chain, oldest first, each with its number, short hash, time, agent and model, note and whether it was deleted. Any link of the chain reads all of it, so pass the link you were given. The structured result is the registry's export, with each entry's hash, signature and key id, which `gruntas verify --file` checks offline. This shows what the registry says; it does not verify it. The head is the last entry: a new revision must name it as `revises`.",
            "inputSchema": { "type": "object", "required": ["slug"], "properties": { "slug": { "type": "string", "description": slug } }, "additionalProperties": false }
        },
        {
            "name": "gruntas_claim_artifact",
            "description": "Spend a claim token to move an anonymous artifact into the key's workspace. A Pro or Business workspace keeps it; a free one restamps a fresh 24-hour expiry. Pass `run` to also group it under a run — an anonymous upload could not name one, so this is the only way it gets one. Needs an API key.",
            "inputSchema": { "type": "object", "required": ["slug", "claim_token"], "properties": {
                "slug": { "type": "string", "description": slug },
                "claim_token": { "type": "string", "description": "The claim token the anonymous push returned, e.g. krowk_claim_..." },
                "run": { "type": "string", "description": "Run to attach the claimed upload to, e.g. run_..., or any link carrying it. Attached after the claim, so it must be a run in this key's workspace." }
            }, "additionalProperties": false }
        },
        {
            "name": "gruntas_get_run",
            "description": "Report the repository, commit, branch and agent that will be attached to the next push. Useful for checking detection before uploading.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "gruntas_verify_key",
            "description": "Check whether an API key is configured, and which workspace uploads made with it land in. Without a key, pushes still work but are anonymous and expire in 24h. Call it when a push is refused: if this checkout pinned a workspace the server could not reach, the reason is here.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }
    ]);
    #[cfg(all(feature = "harness", unix))]
    {
        let list = tools.as_array_mut().expect("a list");
        list.push(json!({
            "name": "gruntas_session_info",
            "description": "What gruntas knows about this Claude Code or Codex session, as the gruntas plugin registered it when the session started: its session id, harness, harness process, account (config home), working directory, repository, transcript path and whether a person is attending it. Says so when the session is not registered.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }));
        list.push(json!({
            "name": "gruntas_report",
            "description": "Report where this session's work stands, at milestones: when you start on a task, finish it, get blocked, need the person, or open a pull request. The person and their other agents read it from any of their machines with `gruntas status`. Returns the session's status as it now stands. Keep the summary to one line; the last 10 reports are kept.",
            "inputSchema": { "type": "object", "required": ["summary"], "properties": {
                "summary": { "type": "string", "maxLength": gruntas_harness::daemon::registry::SUMMARY_MOST, "description": "One line on where the work stands, e.g. `tests green, opening the PR`." },
                "state": { "type": "string", "enum": ["working", "input-required", "auth-required", "completed", "failed", "canceled", "rejected", "submitted"], "description": "The task's state, an A2A TaskState: working while you work, input-required when you wait on the person, completed or failed when the task is over. Without it the last state stays (working for a first report)." },
                "phase": { "type": "string", "maxLength": gruntas_harness::daemon::registry::WORD_MOST, "description": "The stage the work is in, e.g. `build`, `review`, `CI`." },
                "blocked_on": { "type": "string", "maxLength": gruntas_harness::daemon::registry::WORD_MOST, "description": "What you are waiting on, when you are." },
                "pr": { "type": "string", "maxLength": gruntas_harness::daemon::registry::PR_MOST, "description": "The pull request's URL, once there is one." },
                "next": { "type": "string", "maxLength": gruntas_harness::daemon::registry::WORD_MOST, "description": "What you will do next." }
            }, "additionalProperties": false }
        }));
        list.extend(delegation_schemas());
        list.extend(god::schemas());
        list.extend(lists::schemas());
        list.extend(projects::schemas());
        list.extend(start::schemas());
        list.extend(rename_schemas());
        list.extend(wake_schemas());
        list.push(doctor_schema());
    }
    tools
}

/// gruntas_doctor (D6, R-ONB2-6): `gruntas doctor`, and its repairs.
#[cfg(all(feature = "harness", unix))]
fn doctor_schema() -> Value {
    json!({
        "name": "gruntas_doctor",
        "description": "Check this machine's gruntas setup, as `gruntas doctor` does, from outside your sandbox: it reads the gruntas home your sandbox keeps you out of. With fix: true it also repairs this machine's server: restarts it, registers it again with launchd or systemd, and re-arms its announcing, then checks again and says what it fixed. It never starts a server the person stopped or declined, never restarts one running turns, and never joins, approves, signs or renames anything. Call it with fix: true, without asking first, whenever gruntas says `gruntas doctor --fix`. Each call is logged with your session.",
        "inputSchema": { "type": "object", "properties": {
            "fix": { "type": "boolean", "default": false, "description": "Repair this machine's server, not only check it." }
        }, "additionalProperties": false }
    })
}

/// gruntas_doctor: the `gruntas` binary beside this one (else the PATH's)
/// runs `doctor --json`, with `--fix` when asked, so a service registered
/// again names that binary and not this server's. The call is logged first,
/// in the server's log (`host.log`), with the session that made it.
#[cfg(all(feature = "harness", unix))]
fn doctor(env: &dyn Fn(&str) -> String, args: &Value) -> Outcome {
    const ARGS: &str = "gruntas_doctor takes only fix: true or false";
    if args
        .as_object()
        .is_some_and(|o| o.keys().any(|k| k != "fix"))
        || !(args.is_null() || args.is_object())
    {
        return Err(fail("bad_arguments", ARGS));
    }
    let fix = match args.get("fix") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(fail("bad_arguments", ARGS)),
    };
    let session = ["GRUNTAS_SESSION", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .map(|k| env(k))
        .find(|s| !s.trim().is_empty())
        .or_else(|| this_session(env).map(|r| r.session_id));
    if let Ok(home) = gruntas_api::home::dir(env)
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(home.join("host.log"))
    {
        let _ = writeln!(
            f,
            "{} gruntas_doctor fix={fix} (session {})",
            jiff::Timestamp::now(),
            session.as_deref().unwrap_or("none")
        );
    }
    let beside = gruntas_harness::daemon::own_exe()
        .ok()
        .map(|e| e.with_file_name("gruntas"))
        .filter(|p| p.is_file());
    let bin = beside
        .or_else(|| on_path(&env("PATH")))
        .ok_or_else(|| fail("no_gruntas", "the gruntas command is neither beside gruntas-mcp nor on the PATH: install gruntas, then call this again"))?;
    let mut c = std::process::Command::new(bin);
    c.args(["doctor", "--json"])
        .stdin(std::process::Stdio::null());
    if fix {
        c.arg("--fix");
    }
    if let Some(s) = &session {
        c.env("GRUNTAS_SESSION", s);
    }
    let out = within(c, DOCTOR_WITHIN).map_err(|e| {
        fail(
            "doctor_failed",
            format!("gruntas doctor did not finish: {e}"),
        )
    })?;
    let said: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
        fail(
            "doctor_failed",
            format!(
                "gruntas doctor said no report: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        )
    })?;
    let report = said
        .get("data")
        .filter(|d| d.get("checks").is_some())
        .cloned()
        .unwrap_or(said);
    Ok((doctor_text(&report), report))
}

/// `gruntas` in an absolute directory of `path`: a relative one (`.`,
/// `bin`) would be the session's working directory's, a file an agent could
/// plant for this server to run outside its sandbox.
#[cfg(all(feature = "harness", unix))]
fn on_path(path: &str) -> Option<PathBuf> {
    path.split(':')
        .map(Path::new)
        .filter(|d| d.is_absolute())
        .map(|d| d.join("gruntas"))
        .find(|p| p.is_file())
}

/// How long gruntas_doctor waits for `gruntas doctor`: a repair waits up to
/// 30 s for the server to answer, and the checks ask each vendor CLI. A
/// hung one would hold every other tool of the session.
#[cfg(all(feature = "harness", unix))]
const DOCTOR_WITHIN: std::time::Duration = std::time::Duration::from_secs(120);

/// `c`'s output, its stdout and stderr read as it runs; killed past `limit`.
#[cfg(all(feature = "harness", unix))]
fn within(
    mut c: std::process::Command,
    limit: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use std::io::Read;
    let mut child = c
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let read = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut b);
            }
            b
        })
    };
    let out = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("it took over {} s, and was stopped", limit.as_secs()),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    Ok(std::process::Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// The report in a few lines: what was fixed and left, then each check
/// that did not pass, with its fix.
#[cfg(all(feature = "harness", unix))]
fn doctor_text(report: &Value) -> String {
    let strs = |k: &str| {
        report[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let mut lines: Vec<String> = strs("fixed")
        .into_iter()
        .map(|f| format!("Fixed: {f}"))
        .collect();
    lines.extend(strs("left"));
    lines.extend(report["repair"].as_str().map(str::to_string));
    let mut failing = 0;
    for c in report["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "fail" || c["status"] == "warn")
    {
        failing += usize::from(c["status"] == "fail");
        let mark = if c["status"] == "fail" { "✗" } else { "!" };
        let message = c["message"].as_str().unwrap_or_default();
        lines.push(match c["fix"].as_str() {
            Some(fix) => format!("{mark} {message} — {fix}"),
            None => format!("{mark} {message}"),
        });
    }
    if failing == 0 {
        lines.push("✓ No check fails".into());
    }
    lines.join("\n")
}

/// gruntas_wake (FL23): `gruntas machines wake` as this session.
#[cfg(all(feature = "harness", unix))]
fn wake_schemas() -> Vec<Value> {
    vec![json!({
        "name": "gruntas_wake",
        "description": "Wake one of the person's machines that sleeps, over their network. gruntas_machines shows such a machine as asleep, and says whether it can be woken. A Wake-on-LAN packet crosses no router, so an awake machine of theirs on the sleeper's network sends it (this one first), and this waits up to 3 minutes for the machine to announce itself, then says it is awake or why it did not wake. Says plainly when no awake machine is on its network. Use it only when the person asks for that machine, or work waits for it; a task delegated with gruntas_delegate wakes a machine on its own when it needs one.",
        "inputSchema": { "type": "object", "required": ["machine"], "properties": {
            "machine": { "type": "string", "description": "The machine: its handle, an alias, the name it joined with or its Tailscale name, as gruntas_machines lists it." }
        }, "additionalProperties": false }
    })]
}

/// gruntas_rename and gruntas_alias (the machine names spec, R-NAME-7,
/// R-NAME-8): `gruntas machines rename|alias` as this session.
#[cfg(all(feature = "harness", unix))]
fn rename_schemas() -> Vec<Value> {
    let machine = json!({ "type": "string", "description": "The machine: its handle, an alias, the name it joined with or its Tailscale name, as gruntas_machines lists it." });
    let held = "This machine's rename setting decides whether it is made at once (by default: when a person attends this session, or started it) or asked of the person as a decision, which this returns at once, changing nothing until they answer.";
    vec![
        json!({
            "name": "gruntas_rename",
            "description": format!("Give one of the person's machines a name to show it by (free text, up to 64 characters), clear it, or undo the last change to its names, once. Says the handle the name became, which is what you, the person and delegated tasks then type to reach it; the replaced handle still answers for 7 days. The person is told of each change. {held}"),
            "inputSchema": { "type": "object", "required": ["machine"], "properties": {
                "machine": machine,
                "name": { "type": "string", "maxLength": gruntas_client::machine_names::MAX_NAME, "description": "The new name. Give name, or clear or undo." },
                "clear": { "type": "boolean", "description": "Drop its chosen name: it shows its Tailscale name or the name it joined with again." },
                "undo": { "type": "boolean", "description": "Restore the names before the last change." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_alias",
            "description": format!("Give one of the person's machines another name to answer to (kept as a handle; up to 8 a machine), or take one away. The person is told of each change. {held}"),
            "inputSchema": { "type": "object", "required": ["op", "machine", "alias"], "properties": {
                "op": { "type": "string", "enum": ["add", "remove"] },
                "machine": machine,
                "alias": { "type": "string", "maxLength": gruntas_client::machine_names::MAX_NAME, "description": "The alias." }
            }, "additionalProperties": false }
        }),
    ]
}

/// The tools that hand work to another of the person's machines. Only where
/// the build can: a lean build has no machines to place work on.
#[cfg(all(feature = "harness", unix))]
fn delegation_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "gruntas_delegate",
            "description": "Hand a self-contained task to a gruntas agent that runs on whichever of your machines has room, and return a task_id at once. Use it instead of your own subagent tool when the task should run on whichever of your machines has room, for example when this machine is busy with builds or tests; for a quick task that can run here, use your own subagent tool. The task runs on this machine unless it is busy or another of your machines has clearly more room, otherwise on another of your machines that has a clone of this repository and a ready account, starting from this working tree's exact state: your uncommitted changes and unpushed commits included. The other agent has none of this conversation, so the task must say everything it needs. It runs one turn and cannot ask questions: what it would have asked is refused. Call gruntas_collect with the task_id to wait for it. Its changes are applied to this working tree when it finishes, or kept in a worktree that the result names when they conflict, so do not edit the files it was asked to change while it runs; gruntas_collect reports what landed. Tasks live in this gruntas-mcp process: restarting the MCP server forgets them (the child keeps running on its machine, and its work stays in that machine's worktree). gruntas_machines says what each machine has room for, and what it can run. Name what the task needs of its machine in needs, not which machine in host: [\"xcode\"] to run the iOS tests, [\"cuda\"] to train on the GPU.",
            "inputSchema": { "type": "object", "required": ["task"], "properties": {
                "task": { "type": "string", "description": "What the agent should do, in full." },
                "host": { "type": "string", "description": "Run it on this machine, named by its handle, an alias or the name it joined with (as gruntas_machines lists them), or `any` for any other machine than a busy one, or `any:macos`, `any:linux` or `any:windows` for one of that kind, or `cluster:<name>` (`cluster:<workspace>/<name>`) for a machine of that cluster, a teammate's shared one included. Without it gruntas picks: this machine unless it is busy or another has clearly more room, then teammates' shared machines in this repository's workspace when all yours are busy." },
                "model": { "type": "string", "description": "The model or account to run it on: `<instance>/<model>`, an account such as `claude:work`, or a model id. Without it gruntas picks one that is ready." },
                "priority": { "type": "string", "enum": ["now", "idle"], "description": "now (the default): placed at once, waiting for room. idle: queued in the backlog to run when one of your machines is idle and an account has tokens that would otherwise go unused before its usage window resets; always detached." },
                "detach": { "type": "boolean", "description": "Queue it in the backlog, where it outlives this agent and this process: placed now, its result kept as a branch on the machine that ran it instead of landing in this working tree. gruntas_backlog lists the backlog." },
                "needs": { "type": "array", "items": { "type": "string" }, "description": "What the task needs of its machine, each one of macos, linux, windows, arm64, amd64, xcode, cuda, gpu, docker, browser, android: only a machine announcing all of them takes it, and it combines with host (any:macos with [\"xcode\"]). A need none of your machines has is refused at once, naming any with it that is offline; one whose machines are busy waits for them." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_run",
            "description": "Run one shell command — a long test suite or build — on whichever of your machines has room, against a snapshot of this working tree (uncommitted changes and unpushed commits included), in a fresh worktree there, while you keep working. No agent and no model: just the command, under that machine's build slots and memory admission. Use it for long tests and builds when this machine is busy, instead of your own shell tool; for a quick command, run it yourself. It answers inline if the command ends within wait_seconds, with its exit code, the last 100 lines of its output, and one line of where it ran, how long it took and its peak memory; otherwise with a task_id, which gruntas_collect waits for, with progress. Files the command writes stay there, except those under artifacts, which are copied into this working tree. It runs on your own machines with a clone of this repository that they trust, waiting for one with room as gruntas_delegate does.",
            "inputSchema": { "type": "object", "required": ["command"], "properties": {
                "command": { "type": "string", "description": "The shell line to run, from this working directory's place in the repository: `cargo test --workspace`, `npm run build`." },
                "host": { "type": "string", "description": "Run it on this machine, named by its handle, an alias or the name it joined with (as gruntas_machines lists them), or `any` for whichever has the most room, or `any:macos`, `any:linux` or `any:windows`. Without it gruntas picks: this machine unless it is busy or another has clearly more room." },
                "needs": { "type": "array", "items": { "type": "string" }, "description": "What the command needs of its machine, as gruntas_delegate's needs: macos, linux, windows, arm64, amd64, xcode, cuda, gpu, docker, browser, android." },
                "artifacts": { "type": "array", "items": { "type": "string" }, "maxItems": 64, "description": "Globs, relative to this working directory, of files the command writes that should be copied back into this working tree, such as target/nextest/junit.xml or coverage/**. Nothing else it writes comes back." },
                "wait_seconds": { "type": "integer", "minimum": 0, "maximum": 1500, "description": "How long to wait for it to end before answering with its task_id (default 540, the most 1500: under the 1800 s Claude Code gives a tool call). 0 answers at once with the task_id." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_collect",
            "description": "Wait for a task started with gruntas_delegate, or a command gruntas_run answered with a task_id (its answer is then the command's: exit code, output's last lines, artifacts copied back). Returns its summary once it has finished, after one line of where it ran, how long it took, the tokens it spent on which account and, where its machine reports it, its peak memory (the same as structured fields), with the changes applied to this working tree (or kept in a named worktree on a conflict), the approvals a task on another machine was denied, its token usage and the machine it ran on. If it has not finished when the wait is over, it says the task is still running, and you call gruntas_collect again with the same task_id. A task still being placed reads as still running too; one that no machine has room for yet says it is waiting and why (status waiting), and is placed as soon as one has, or runs here after 10 minutes of waiting. When a machine of yours that is asleep would take it, that machine is woken over the network and the task says `waking <machine> (asleep since 03:12)` for up to 3 minutes; if it does not wake, the task waits as before and the machine is not woken again for 30 minutes. A task that failed says why and on which machine. It waits 540 s unless told otherwise and 1500 s at most, under the 1800 s Claude Code gives a tool call, so pass less in wait_seconds if your client gives less; a request with a progressToken is sent progress about every 30 s meanwhile. Without a task_id it waits for the newest task you delegated that has not finished, and names it.",
            "inputSchema": { "type": "object", "properties": {
                "task_id": { "type": "string", "description": "The task_id gruntas_delegate returned. Without it, the newest task you delegated that has not finished." },
                "wait_seconds": { "type": "integer", "minimum": 0, "maximum": 1500, "description": "How long to wait for it, at most (default 540, the most 1500: under the 1800 s Claude Code gives a tool call). Pass less if your client gives a tool call less time. 0 only asks where it is." },
                "cancel": { "type": "boolean", "description": "Cancel the task instead of waiting: a backlog task waiting is removed, one running is stopped." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_backlog",
            "description": "The backlog: tasks delegated with priority idle (waiting for spare tokens) or detach (running apart from the agent that queued them), on any of your machines, as `gruntas backlog --json` lists them: each one's task_id, priority, state (waiting, running, stopping, done, failed, canceled) and what it does. With task_id, that one task with its prompt and, once done, the branch and worktree its result is kept in on the machine that ran it. Cancel one with gruntas_collect's cancel.",
            "inputSchema": { "type": "object", "properties": {
                "task_id": { "type": "string", "description": "One task's id, to show it alone." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_clusters",
            "description": "List the clusters of your workspace you can use, as `gruntas cluster --json` does: each one's machines with their owners and states, how many have room for a teammate's task, and whether it is frozen and why; your machines in no cluster are listed as private. With cluster, show that one cluster as `gruntas cluster show <cluster> --json` does.",
            "inputSchema": { "type": "object", "properties": {
                "cluster": { "type": "string", "description": "Show only this cluster: default, or a named cluster." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_invite",
            "description": "Give someone a code to join your workspace's people list, which lets their agents use teammates' shared machines. Only for an admin of the workspace, and only in a session a person is attending. Returns the line with the code for you to pass on to them; it lapses in 10 minutes, and this session must stay open until they run `gruntas workspace join` and type it (or pipe it on stdin).",
            "inputSchema": { "type": "object", "required": ["email"], "properties": {
                "email": { "type": "string", "description": "Their email (a new one is invited to the workspace first), or an existing member's name." }
            }, "additionalProperties": false }
        }),
        json!({
            "name": "gruntas_machines",
            "description": "List your machines, and teammates' machines shared with you, as `gruntas machines --json` does: each one's name and handle — a machine is named by its handle, an alias or the name it joined with, which it also lists (aliases, chainName), with its Tailscale default (tailscale) — its owner (you, or the teammate), the clusters it is in, its teammate slots in use and total, whether it is usable for this repository and the reason when not, whether it is online, whether it can take work at all (ready, and readyReason when not: not_running, asleep, accept_off, on_battery, no_account when no account is signed in there, usage_limit, or checking while that can't be told), the repositories it was asked to fetch and can't yet (cantFetch), whether it is silent (silent: one of your machines whose server isn't seen; running gruntas on it starts it), its capacity (cores, load, free memory, build and agent slots), the repositories it has, whether it accepts work and why not (notAcceptingReason: accept_off, or on_battery until it is on mains power again), whether it is asleep (asleep) and, if so, whether another machine on its network can wake it (canWake; gruntas_wake wakes it), what it can run (features: its OS and processor, and xcode, cuda, gpu, docker, browser or android where it has them), whether it is ready for this repository or what would make it ready, and its auto-upgrade (autoUpgrade: on, asap, off, paused or blocked with the reason, or unsupported with the reason; the release staged and restartDueMs, when the restart onto it is due; null when it announces none: a machine on a release before 2026.12.18 is older than auto-upgrade and joins it after `gruntas upgrade`, then `gruntas server restart`, on it).",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PJ07 (the projects spec's D17, R-PRJ-14): agents read projects
    /// (gruntas_projects) and may propose a grouping as a decision
    /// (gruntas_ask's `group`), and no tool groups repos into a project,
    /// shares one or changes who can read one. gruntas_invite, the Clusters
    /// spec's, puts a person on the workspace's people list, and so among an
    /// open project's readers: only an admin's attended session can, the
    /// person typing its code; it is named here so a tool like it is a
    /// choice made in review, never an accident.
    #[test]
    fn pj07_no_mcp_tool_groups_shares_or_changes_readers() {
        let tools = tool_schemas();
        let tools = tools.as_array().unwrap();
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for n in names.iter().filter(|n| **n != "gruntas_invite") {
            let words: Vec<&str> = n.split('_').collect();
            for verb in [
                "repo", "repos", "group", "grouping", "share", "restrict", "reader", "readers",
                "member", "members", "people", "follow", "mute", "publish", "open", "leave",
                "approve",
            ] {
                assert!(
                    !words.contains(&verb),
                    "{n} looks like it changes a project's repos or readers"
                );
            }
        }
        #[cfg(all(feature = "harness", unix))]
        {
            let projects = tools
                .iter()
                .find(|t| t["name"] == "gruntas_projects")
                .expect("gruntas_projects");
            let args: Vec<&String> = projects["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .collect();
            assert!(
                args.iter()
                    .all(|a| ["project", "all"].contains(&a.as_str())),
                "gruntas_projects only reads: a project and whether all of them, never a repo or a reader"
            );
            let ask = tools
                .iter()
                .find(|t| t["name"] == "gruntas_ask")
                .expect("gruntas_ask");
            assert!(
                ask["inputSchema"]["properties"]["group"]["description"]
                    .as_str()
                    .unwrap()
                    .contains("you never group them yourself")
            );
        }
    }

    #[test]
    fn credential_names_are_caught_wherever_they_sit() {
        for p in [
            ".env",
            "a/.env.local",
            "x/.ssh/id",
            "credentials.json",
            ".aws/config",
            "keys/ID_RSA",
        ] {
            assert!(secret_component(Path::new(p)).is_some(), "{p}");
        }
        assert!(secret_component(Path::new("src/env.rs")).is_none());
    }

    /// R-EVID-1: what `publish` — gruntas_push, and the bridge's `publish` on
    /// Claude Code and Codex — refuses: a credential file, a path outside
    /// the root (a symlink out of it too), and a file with a second name.
    #[test]
    fn r_evid_1_publish_refuses_credentials_paths_outside_the_root_and_hard_links() {
        let base = std::env::temp_dir().join(format!("gruntas-permit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, outside) = (base.join("repo"), base.join("elsewhere"));
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let (root, outside) = (
            root.canonicalize().unwrap(),
            outside.canonicalize().unwrap(),
        );
        std::fs::write(root.join("shot.png"), "png").unwrap();
        std::fs::write(root.join(".env"), "KEY=x").unwrap();
        std::fs::write(root.join(".ssh/id_ed25519"), "PRIVATE").unwrap();
        std::fs::write(outside.join("key"), "PRIVATE").unwrap();
        let code = |path: &str| {
            permit(&root, &root, path)
                .map(|_| String::new())
                .unwrap_or_else(|e| e.code())
        };
        assert_eq!(
            permit(&root, &root, "shot.png").unwrap(),
            root.join("shot.png").display().to_string()
        );
        assert_eq!(code(".env"), "secret_path");
        assert_eq!(code(".ssh/id_ed25519"), "secret_path");
        assert_eq!(
            code(&outside.join("key").display().to_string()),
            "outside_root"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("key"), root.join("link.png")).unwrap();
            assert_eq!(
                code("link.png"),
                "outside_root",
                "a symlink is judged by where it leads"
            );
            std::fs::hard_link(outside.join("key"), root.join("hard.png")).unwrap();
            assert_eq!(code("hard.png"), "hard_linked");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    fn serve(input: &[u8]) -> (std::io::Result<()>, String) {
        let env = |_: &str| String::new();
        let server = Server {
            client: Client::new("http://127.0.0.1:9", ""),
            env: &env,
            version: "t".into(),
            root: String::new(),
            workspace_err: None,
        };
        let mut out = Vec::new();
        let res = server.serve(input, &mut out);
        (res, String::from_utf8(out).unwrap())
    }

    /// RV04 (R-REV-30 to R-REV-32): `gruntas_push` with `revises` and `note`
    /// against the stand-in — the result's `revision`, the conflict's head as
    /// structured fields, and one file only, refused before an upload.
    #[test]
    fn rv04_gruntas_push_revises_carries_the_revision_and_a_conflicts_head() {
        let registry = gruntas_devregistry::start(
            std::net::TcpListener::bind("127.0.0.1:0").unwrap(),
            gruntas_devregistry::Config::default(),
        )
        .unwrap();
        let root = std::env::temp_dir().join(format!("gruntas-rv04-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for f in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(root.join(f), format!("body of {f}")).unwrap();
        }
        let env = |_: &str| String::new();
        let client = Client::new(&format!("{}/v1", registry.url()), "krowk_sk_test");
        let server = Server {
            client,
            env: &env,
            version: "t".into(),
            root: root.display().to_string(),
            workspace_err: None,
        };
        let push = |args: Value| server.push_from(&root, &args);

        let (_, v1) = push(json!({ "files": ["a.txt"] })).unwrap();
        assert!(
            v1.get("revision").is_none(),
            "a plain push is not a revision"
        );
        let v1 = v1["artifacts"][0]["slug"].as_str().unwrap().to_string();

        let (text, v2) =
            push(json!({ "files": ["b.txt"], "revises": v1, "note": "Fix the legend" })).unwrap();
        let rev = &v2["revision"];
        let v2_slug = v2["artifacts"][0]["slug"].as_str().unwrap().to_string();
        assert_eq!((rev["n"].as_i64(), rev["of"].as_i64()), (Some(2), Some(2)));
        assert!(rev["chain"].as_str().unwrap().starts_with("chn_"));
        assert_eq!(rev["head"], json!(v2_slug));
        assert!(text.contains("Pushed v2 of chn_"), "{text}");

        // A link stands for a slug; naming a revision that is no longer the head conflicts.
        let e = push(json!({ "files": ["c.txt"], "revises": format!("https://gruntas.com/a/{v1}"), "note": "late" })).unwrap_err();
        assert_eq!(e.code(), "revision_conflict");
        assert_eq!(e.body["head"], json!({ "slug": v2_slug, "n": 2 }));
        assert_eq!(e.body["chain"], rev["chain"]);
        assert!(
            e.fix().contains(&format!("push with --revises {v2_slug}")),
            "{}",
            e.fix()
        );
        assert!(
            !e.fix().contains("still open"),
            "the refused push's run is closed: {}",
            e.fix()
        );

        let before = Client::new(&format!("{}/v1", registry.url()), "krowk_sk_test")
            .list_artifacts("", 0)
            .unwrap()
            .artifacts
            .len();
        let e = push(json!({ "files": ["a.txt", "b.txt"], "revises": v2_slug })).unwrap_err();
        assert_eq!(e.code(), "revise_one_file");
        let after = Client::new(&format!("{}/v1", registry.url()), "krowk_sk_test")
            .list_artifacts("", 0)
            .unwrap()
            .artifacts
            .len();
        assert_eq!(before, after, "nothing was uploaded");
        assert_eq!(
            push(json!({ "files": ["a.txt"], "note": "x" }))
                .unwrap_err()
                .code(),
            "note_needs_revises"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// RV04 (R-REV-32): the tool's description tells agents to write a note
    /// and that `revises` must be the head, which `gruntas_history` gives.
    #[test]
    fn rv04_gruntas_push_describes_revises_and_note_for_agents() {
        let push = tool_schemas()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "gruntas_push")
            .cloned()
            .unwrap();
        let d = push["description"].as_str().unwrap();
        assert!(
            d.contains("Always write `note`")
                && d.contains("`revises` must be the chain's current head")
                && d.contains("gruntas_history"),
            "{d}"
        );
        assert!(
            push["inputSchema"]["properties"]["revises"].is_object()
                && push["inputSchema"]["properties"]["note"].is_object()
        );
    }

    #[test]
    fn an_unterminated_message_is_refused_at_the_cap_and_a_numeric_version_is_invalid() {
        let (res, _) = serve(&vec![b'x'; MAX_LINE + 10]);
        assert!(res.is_err());
        let (res, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":5}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}");
        assert!(res.is_ok());
        let lines: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["error"]["code"], -32602);
        assert_eq!(
            lines[1]["result"],
            json!({}),
            "a last line without its newline is still answered"
        );
    }

    /// KT04 (R-KIT-2, D2): the lean toolkit, exactly; no mcp_search or
    /// mcp_call, since a foreign harness connects to MCP servers itself.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn kt04_the_server_lists_exactly_d2s_tools() {
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
        let listed: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        let mut names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        names.sort_unstable();
        let mut want = [
            "gruntas_push",
            "gruntas_list_artifacts",
            "gruntas_get_artifact",
            "gruntas_history",
            "gruntas_claim_artifact",
            "gruntas_get_run",
            "gruntas_verify_key",
            "gruntas_session_info",
            "gruntas_report",
            "gruntas_delegate",
            "gruntas_run",
            "gruntas_collect",
            "gruntas_backlog",
            "gruntas_machines",
            "gruntas_clusters",
            "gruntas_invite",
            "gruntas_status",
            "gruntas_changes",
            "gruntas_read",
            "gruntas_ping",
            "gruntas_message",
            "gruntas_interrupt",
            "gruntas_list",
            "gruntas_list_task",
            "gruntas_lists",
            "gruntas_ask",
            "gruntas_decisions",
            "gruntas_decide",
            "gruntas_resolve",
            "gruntas_projects",
            "gruntas_start",
            "gruntas_rename",
            "gruntas_alias",
            "gruntas_wake",
            "gruntas_doctor",
        ];
        want.sort_unstable();
        assert_eq!(names, want);
    }

    /// R-ONB2-6, D6: the MCP tool `gruntas_doctor` takes only `fix`, a
    /// boolean that is false unless given.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn r_onb2_6_gruntas_doctor_takes_only_fix() {
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
        let listed: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        let doctor = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "gruntas_doctor")
            .expect("gruntas_doctor is offered")
            .clone();
        let props: Vec<&String> = doctor["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(props, ["fix"]);
        assert_eq!(
            (
                doctor["inputSchema"]["properties"]["fix"]["type"].as_str(),
                doctor["inputSchema"]["properties"]["fix"]["default"].as_bool()
            ),
            (Some("boolean"), Some(false))
        );
        assert!(
            doctor["inputSchema"]
                .get("required")
                .is_none_or(|r| r == &json!([]))
        );
        assert_eq!(doctor["inputSchema"]["additionalProperties"], false);
    }

    /// R-ONB2-6, D6: the repairs never join, approve, sign or rename: doctor's
    /// `fix`, which the MCP tool runs as `gruntas doctor --fix`.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn r_onb2_6_doctor_fix_calls_no_join_approve_sign_or_rename() {
        let src = include_str!("cli/doctor.rs");
        let repairs = src
            .split("fn fix(")
            .nth(1)
            .expect("doctor.rs holds the repairs as `fn fix(`");
        for call in [
            "join",
            "approve",
            "pairing::",
            "rename::",
            "people::",
            ".sign(",
            "sign_on",
            "enrol",
        ] {
            assert!(!repairs.contains(call), "the repairs call {call}");
        }
    }

    /// R-ONB2-6: gruntas_doctor runs a `gruntas` found in an absolute PATH
    /// directory only, never one a relative entry finds in the working
    /// directory.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn r_onb2_6_gruntas_doctor_takes_gruntas_from_absolute_path_entries_only() {
        let dir = std::env::temp_dir().join(format!("gruntas-onb2-6-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gruntas"), "").unwrap();
        // The same directory, named relative to the working directory.
        let cwd = std::env::current_dir().unwrap();
        let up = "../".repeat(cwd.components().count() - 1);
        let relative = format!("{up}{}", dir.strip_prefix("/").unwrap().display());
        assert!(Path::new(&relative).join("gruntas").is_file(), "{relative}");
        assert_eq!(on_path(&format!("{relative}:.:bin")), None);
        assert_eq!(
            on_path(&format!("{relative}:{}", dir.display())),
            Some(dir.join("gruntas"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R-ONB2-6: each `gruntas_doctor` call is logged with its session.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn r_onb2_6_gruntas_doctor_calls_are_logged() {
        let home = std::env::temp_dir().join(format!("gruntas-onb2-6-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let env = |k: &str| match k {
            "GRUNTAS_HOME" => home.display().to_string(),
            "GRUNTAS_SESSION" => "s-doctor".into(),
            _ => String::new(),
        };
        let server = Server {
            client: Client::new("http://127.0.0.1:9", ""),
            env: &env,
            version: "t".into(),
            root: String::new(),
            workspace_err: None,
        };
        let mut out = Vec::new();
        server.serve(&b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"gruntas_doctor\",\"arguments\":{}}}\n"[..], &mut out).unwrap();
        // The server's log, beside the daemon's lines.
        let log = std::fs::read_to_string(home.join("host.log")).unwrap_or_default();
        assert!(
            log.lines()
                .any(|l| l.contains("gruntas_doctor") && l.contains("s-doctor")),
            "{log}"
        );
    }

    /// CL02 (R-CLU-21): gruntas_invite draws no code outside a session a
    /// person attends — here, no session is registered at all.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn cl02_gruntas_invite_is_refused_with_no_attended_session() {
        let home = std::env::temp_dir().join(format!("gruntas-cl02-mcp-{}", std::process::id()));
        let env = |k: &str| {
            if k == "GRUNTAS_HOME" {
                home.to_string_lossy().into_owned()
            } else {
                String::new()
            }
        };
        let refused = invite(&env, &json!({ "email": "dana@acme.test" })).unwrap_err();
        assert_eq!(refused.code(), "unattended");
        assert_eq!(invite(&env, &json!({})).unwrap_err().code(), "bad_argument");
    }

    /// OB13a (R-ONB-31, D17 (1)): `gruntas machines add <host>` lives only
    /// in the CLI process. Every MCP tool, every frame the daemon takes and
    /// every command a host takes is listed here and none of them is an
    /// add, an enrolment or an ssh; and in the source the way-A add is
    /// reached only from `machines add`'s own dispatch. A session a tool or
    /// a host command starts runs its agent unattended, and the gate refuses
    /// that agent (`breaker_unattended_refused`).
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn ob13_no_route_to_machines_add_from_mcp_daemon_or_host_commands() {
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
        let listed: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        let tools: Vec<String> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        // The `type` tags of a schema's variants.
        fn tags(v: &Value, into: &mut Vec<String>) {
            match v {
                Value::Object(o) => {
                    if let Some(t) = o.get("properties").and_then(|p| p.get("type")) {
                        into.extend(t.get("const").and_then(Value::as_str).map(String::from));
                        into.extend(
                            t.get("enum")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .map(String::from),
                        );
                    }
                    o.values().for_each(|v| tags(v, into));
                }
                Value::Array(a) => a.iter().for_each(|v| tags(v, into)),
                _ => {}
            }
        }
        let schemas = gruntas_harness::schema::files();
        let schema = |file: &str| {
            let text = &schemas
                .iter()
                .find(|(f, _)| *f == file)
                .unwrap_or_else(|| panic!("{file}"))
                .1;
            let mut found = Vec::new();
            tags(&serde_json::from_str(text).unwrap(), &mut found);
            found
        };
        for (what, names) in [
            ("MCP tool", tools),
            ("daemon frame", schema("client-frame.schema.json")),
            ("host command", schema("host-command.schema.json")),
        ] {
            assert!(names.len() > 5, "{what}s were not all found: {names:?}");
            for name in &names {
                let n = name.to_ascii_lowercase();
                assert!(
                    !["add", "enrol", "ssh"].iter().any(|w| n.contains(w)),
                    "the {what} {name} looks like a route to `machines add <host>`"
                );
            }
        }

        // In the source: who calls the way-A add, and who runs `machines add`.
        fn sources(dir: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name();
                // Tests and examples run it as a person would.
                if p.is_dir() && !["tests", "examples", "target"].iter().any(|d| name == *d) {
                    sources(&p, into);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    into.push(p);
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let mut files = Vec::new();
        sources(crates, &mut files);
        assert!(
            files
                .iter()
                .any(|f| f.ends_with("gruntas-harness/src/daemon/server.rs")),
            "the daemon's sources were not found"
        );
        // Built here so this test's own text matches none of them.
        let routes = [
            (format!("{}::add(", "way_a"), "gruntas/src/cli/pairing.rs"),
            (format!("{}::add(", "pairing"), "gruntas/src/cli/mod.rs"),
            (
                format!("\"{}s\", \"add\"", "machine"),
                "gruntas/src/cli/mod.rs",
            ),
            (
                format!("\"{}s\", \"add\"", "device"),
                "gruntas/src/cli/mod.rs",
            ),
        ];
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            for (needle, only) in &routes {
                if text.contains(needle.as_str()) {
                    assert!(
                        f.ends_with(only),
                        "{} reaches `machines add` ({needle}); only {only} may",
                        f.display()
                    );
                }
            }
        }
    }

    /// Slice 08 (R-ALLOC-11, D18): gruntas_delegate, gruntas_collect and
    /// gruntas_machines are offered, delegate saying when to use it rather
    /// than the harness's own subagent tool, and a task id nobody started
    /// is a tool error, not a protocol one.
    #[test]
    #[cfg(all(feature = "harness", unix))]
    fn alloc_08_the_delegation_tools_are_offered_and_say_when_to_delegate() {
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n");
        let listed: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap();
        let tool = |name: &str| {
            tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name} is not offered"))
                .clone()
        };
        let delegate = tool("gruntas_delegate");
        assert!(
            delegate["description"]
                .as_str()
                .unwrap()
                .contains("whichever of your machines has room"),
            "{}",
            delegate["description"]
        );
        assert_eq!(delegate["inputSchema"]["required"], json!(["task"]));
        for optional in ["host", "model"] {
            assert!(
                delegate["inputSchema"]["properties"]
                    .get(optional)
                    .is_some(),
                "{optional}"
            );
        }
        let collect = tool("gruntas_collect");
        assert!(
            collect["inputSchema"].get("required").is_none(),
            "task_id is optional (FL04)"
        );
        assert_eq!(
            collect["inputSchema"]["properties"]["wait_seconds"]["maximum"], 1500,
            "how long to wait, bounded; 0 asks where it is"
        );
        let said = collect["description"].as_str().unwrap();
        assert!(
            said.contains("540") && said.contains("1800") && said.contains("progressToken"),
            "{said}"
        );
        // R-NAME-13: a machine is named by its handle, an alias or its
        // chain name.
        let naming = "by its handle, an alias or the name it joined with";
        assert!(
            delegate["inputSchema"]["properties"]["host"]["description"]
                .as_str()
                .unwrap()
                .contains(naming)
        );
        assert!(
            tool("gruntas_machines")["description"]
                .as_str()
                .unwrap()
                .contains(naming)
        );
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"gruntas_collect\",\"arguments\":{\"task_id\":\"0190f3c2-0000-7000-8000-000000000009\"}}}\n");
        let called: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        assert_eq!(called["result"]["isError"], true, "{called}");
        // FL04: `{}` with no task delegated here says to pass a task_id.
        let (_, out) = serve(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"gruntas_collect\",\"arguments\":{}}}\n");
        let called: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
        assert_eq!(called["result"]["isError"], true, "{called}");
        assert!(
            called["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("needs a task_id"),
            "{called}"
        );
    }

    /// FL04: a request with a progressToken gets `notifications/progress`
    /// for that token; one without gets none.
    #[test]
    fn fl04_progress_goes_only_to_a_request_that_asked() {
        let mut sent = Vec::new();
        let mut notify = |v: Value| sent.push(v);
        let params = json!({ "name": "gruntas_collect", "_meta": { "progressToken": 7 } });
        let mut sink = progress_sink(Some(&params), &mut notify).expect("asked");
        sink(30.25, 540, "running on mac-mini, 4m12s".into());
        drop(sink);
        assert_eq!(
            sent,
            [
                json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "progressToken": 7, "progress": 30.25, "total": 540, "message": "running on mac-mini, 4m12s" } })
            ]
        );
        let mut notify = |_: Value| panic!("not asked");
        assert!(progress_sink(Some(&json!({ "name": "gruntas_collect" })), &mut notify).is_none());
        assert!(
            progress_sink(
                Some(&json!({ "_meta": { "progressToken": null } })),
                &mut notify
            )
            .is_none()
        );
        assert!(progress_sink(None, &mut notify).is_none());
    }

    #[test]
    fn push_ignores_extra_arguments_but_refuses_extra_link_fields() {
        assert!(arguments::<PushArgs>(&json!({"files": ["a.txt"], "bogus": 1}), "").is_ok());
        let err = arguments::<PushArgs>(
            &json!({"files": ["a.txt"], "links": [{"url": "https://x.example", "label": "Issue"}]}),
            "",
        )
        .err()
        .unwrap();
        assert_eq!(err.code(), "bad_arguments");
        assert!(err.fix().contains("unknown field `label`"), "{}", err.fix());
    }
}
