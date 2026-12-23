//! Artifact revisions (the artifact-revisions spec): a declare that
//! `revises` the chain's head, the head re-checked at finalize, the signed
//! ledger (`gruntas_client::revision`) under the stand-in's public dev key,
//! the ledger read, restore and the ledger keys. The shapes are
//! `gruntas-core/tests/fixtures/artifact_revisions_wire.json`'s.
//!
//! A chain is made when it is first needed — a revise, a restore or a
//! ledger read — with the artifact as its v1, so an artifact never revised
//! reads exactly as it did before revisions.

use crate::auth::{authenticate, free_plan};
use crate::encode::Json;
use crate::errors::{error, not_found, refuse_if_gone};
use crate::http::{Req, Resp};
use crate::store::{
    ANONYMOUS_WORKSPACE, App, Artifact, DEFAULT_VISIBILITY, EPHEMERAL_LIFETIME, Store,
    generate_slug, readable, rfc3339_nano, share_readable,
};
use crate::view::{serialize_artifact, storage_key_for};
use gruntas_client::e2e::{hex, unhex};
use gruntas_client::revision::{
    DEV_SEED, Entry, Ledger, MAX_REVISIONS, Metadata, Revision, SignedEntry, Signer,
};

/// One chain: its revisions' slugs, signed entries and the metadata each
/// signed, in order. The metadata is kept as signed, so a later change to
/// the artifact (a run attached) never changes what the ledger shows
/// (R-REV-12).
pub struct Chain {
    pub entries: Vec<(String, SignedEntry, Metadata)>,
}

/// What a revise asks for, checked before a slug is minted.
pub struct Revise<'a> {
    pub target: &'a str,
    pub workspace: &'a str,
    pub anonymous: bool,
    /// The visibility named in the declare, empty for none.
    pub visibility: &'a str,
}

/// Refuses a revise as the registry does (R-REV-10, R-REV-11, R-REV-13,
/// R-REV-14), or answers the chain's visibility for the new revision.
pub fn check_revise(s: &mut Store, r: &Revise) -> Result<String, Resp> {
    let Some(target) = s.artifacts.get(r.target).filter(|a| a.deleted_at.is_none()) else {
        return Err(not_found());
    };
    // A private chain's existence is private: anyone who may not revise it
    // and may not read it is told nothing.
    let outsider =
        r.anonymous || (target.workspace != r.workspace && target.workspace != ANONYMOUS_WORKSPACE);
    if outsider {
        return Err(if target.visibility == DEFAULT_VISIBILITY {
            forbidden()
        } else {
            not_found()
        });
    }
    if target.workspace == ANONYMOUS_WORKSPACE {
        return Err(error(
            422,
            "revision_needs_claim",
            &format!(
                "{} was pushed without a key — claim it first, then revise it",
                target.slug
            ),
            None,
        ));
    }
    if target.state != "ready" {
        return Err(error(
            422,
            "invalid",
            &format!(
                "{} is not finalized, so it cannot be revised yet",
                target.slug
            ),
            None,
        ));
    }
    let visibility = target.visibility.clone();
    if !r.visibility.is_empty() && r.visibility != visibility {
        let m = format!(
            "a revision takes its chain's visibility ({visibility}); leave visibility out, or change the whole chain's"
        );
        return Err(error(
            422,
            "revision_visibility",
            &m,
            Some(Json::map([("visibility", Json::str(&visibility))])),
        ));
    }
    let chain = ensure_chain(s, r.target);
    head_is(s, &chain, r.target)?;
    Ok(visibility)
}

fn forbidden() -> Resp {
    error(
        403,
        "revision_forbidden",
        "only an API key of the workspace that owns an artifact can revise it",
        None,
    )
}

/// Refuses unless `slug` is the chain's head and the chain has room.
fn head_is(s: &Store, chain: &str, slug: &str) -> Result<(), Resp> {
    let entries = &s.chains[chain].entries;
    if entries.len() >= MAX_REVISIONS {
        return Err(error(
            422,
            "revision_limit",
            &format!("{chain} holds {MAX_REVISIONS} revisions, the most a chain holds"),
            None,
        ));
    }
    let (head, n) = (&entries.last().expect("a chain has v1").0, entries.len());
    if head != slug {
        let at = entries
            .iter()
            .position(|(x, _, _)| x == slug)
            .map_or(String::new(), |i| format!(" is v{}", i + 1));
        let m = format!(
            "{slug}{at}; the head is {head} (v{n}). Look at it, then push with --revises {head}"
        );
        let details = Json::map([
            (
                "head",
                Json::map([("slug", Json::str(head)), ("n", Json::Int(n as i64))]),
            ),
            ("chain", Json::str(chain)),
        ]);
        return Err(error(409, "revision_conflict", &m, Some(details)));
    }
    Ok(())
}

/// The artifact's chain, made with it as v1 when it has none.
fn ensure_chain(s: &mut Store, slug: &str) -> String {
    let a = &s.artifacts[slug];
    if !a.chain.is_empty() {
        return a.chain.clone();
    }
    let id = generate_slug("chn");
    s.chains.insert(id.clone(), Chain { entries: vec![] });
    append(s, &id, slug);
    id
}

fn metadata(a: &Artifact) -> Metadata {
    // The production record: the metadata's top-level strings.
    let record = a
        .metadata
        .as_deref()
        .and_then(|m| serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(m).ok())
        .map(|m| {
            m.into_iter()
                .filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Metadata {
        note: a.note.clone(),
        filename: a.filename.clone(),
        content_type: a.content_type.clone(),
        byte_size: a.byte_size as u64,
        run: a.run.clone(),
        record,
    }
}

/// Appends `slug` to `chain` as its next revision, signed.
fn append(s: &mut Store, chain: &str, slug: &str) {
    let now = s.now().as_second() as u64;
    let a = &s.artifacts[slug];
    let md = metadata(a);
    let entries = &s.chains[chain].entries;
    let entry = Entry {
        chain: chain.to_owned(),
        n: entries.len() as u32 + 1,
        prev: entries.last().map_or([0; 32], |(_, e, _)| e.hash()),
        content: unhex(&a.checksum)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; 32]),
        metadata: md.digest().expect("the stand-in's metadata fits"),
        created: now,
    };
    let signed = Signer::from_seed(&DEV_SEED)
        .sign(&entry)
        .expect("the stand-in's chain ids fit");
    s.chains
        .get_mut(chain)
        .unwrap()
        .entries
        .push((slug.to_owned(), signed, md));
    s.artifacts.get_mut(slug).unwrap().chain = chain.to_owned();
}

/// At finalize, under the store's one lock, before the artifact is ready:
/// the head it revises is still the head, and the chain has room
/// (R-REV-11). Nothing to check for an artifact that revises nothing.
pub fn finalize_check(s: &Store, slug: &str) -> Result<(), Resp> {
    let a = &s.artifacts[slug];
    if a.revises.is_empty() || !a.chain.is_empty() {
        return Ok(());
    }
    let chain = s
        .artifacts
        .get(&a.revises)
        .map(|t| t.chain.clone())
        .unwrap_or_default();
    if chain.is_empty() {
        return Err(not_found());
    }
    head_is(s, &chain, &a.revises)
}

/// Once it is ready: the revision appended to its chain, signed.
pub fn on_finalize(s: &mut Store, slug: &str) {
    let a = &s.artifacts[slug];
    if a.revises.is_empty() || !a.chain.is_empty() {
        return;
    }
    let chain = s.artifacts[&a.revises].chain.clone();
    append(s, &chain, slug);
}

/// The artifact read's `revision`: where it stands in its chain, and the
/// RFC 5829 relations, as API URLs. None for an artifact in no chain.
pub fn serialize_revision(s: &Store, a: &Artifact) -> Option<Json> {
    let entries = &s.chains.get(&a.chain)?.entries;
    let n = entries.iter().position(|(x, _, _)| x == &a.slug)? + 1;
    let api = format!("{}/v1/artifacts", &a.url[..a.url.len() - a.slug.len() - 3]);
    let head = &entries.last()?.0;
    let mut relations = vec![
        (
            "latest-version".to_owned(),
            Json::str(format!("{api}/{head}")),
        ),
        (
            "version-history".to_owned(),
            Json::str(format!("{api}/{}/revisions", a.slug)),
        ),
    ];
    if n > 1 {
        relations.push((
            "predecessor-version".to_owned(),
            Json::str(format!("{api}/{}", entries[n - 2].0)),
        ));
    }
    if n < entries.len() {
        relations.push((
            "successor-version".to_owned(),
            Json::str(format!("{api}/{}", entries[n].0)),
        ));
    }
    Some(Json::map([
        ("n", Json::Int(n as i64)),
        ("of", Json::Int(entries.len() as i64)),
        ("chain", Json::str(&a.chain)),
        ("head", Json::str(head)),
        ("note", Json::str(&a.note)),
        ("relations", Json::map_of(relations)),
    ]))
}

/// The artifact, readable by this caller, or the refusal a read gives.
fn readable_artifact<'a>(
    s: &'a Store,
    req: &Req,
    workspace: &str,
    slug: &str,
) -> Result<&'a Artifact, Resp> {
    let share = req.query_get("share");
    s.artifacts
        .get(slug)
        .filter(|a| readable(a, workspace) || share_readable(a, &share))
        .ok_or_else(not_found)
}

/// The revision routes, under `/v1`.
pub fn route(app: &App, req: &Req, method: &str, path: &[&str]) -> Resp {
    match (method, path) {
        ("GET" | "HEAD", ["artifacts", slug, "revisions"]) => ledger(app, req, slug),
        ("POST", ["artifacts", slug, "restorations"]) => restore(app, req, slug),
        ("GET" | "HEAD", ["ledger_keys"]) => keys(),
        _ => crate::no_such_endpoint(),
    }
}

/// `GET /v1/artifacts/:slug/revisions`: the chain's ledger (R-REV-15).
pub fn ledger(app: &App, req: &Req, slug: &str) -> Resp {
    let workspace = match authenticate(req) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let mut s = app.lock();
    let a = match readable_artifact(&s, req, &workspace, slug) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if a.chain.is_empty() {
        if let Some(r) = refuse_if_gone(&s, a) {
            return r;
        }
        if a.state != "ready" {
            return not_found();
        }
    }
    let chain = ensure_chain(&mut s, slug);
    let revisions = s.chains[&chain]
        .entries
        .iter()
        .map(|(slug, signed, md)| {
            let a = &s.artifacts[slug];
            let gone = a.deleted_at.is_some();
            Revision {
                signed: signed.clone(),
                slug: slug.clone(),
                deleted_at: a.deleted_at.map(rfc3339_nano),
                metadata: (!gone).then(|| md.clone()),
                url: (!gone).then(|| a.file_url.clone()),
                bytes: None,
            }
        })
        .collect();
    let l = Ledger {
        chain,
        visibility: s.artifacts[slug].visibility.clone(),
        revisions,
    };
    Resp::json(200, &Json::Raw(l.to_json().to_string()))
}

/// `POST /v1/artifacts/:slug/restorations`: a new head carrying `slug`'s
/// bytes, copied here, noted `Restored v<n>` (R-REV-19).
pub fn restore(app: &App, req: &Req, slug: &str) -> Resp {
    let workspace = match authenticate(req) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let mut s = app.lock();
    let Some(a) = s.artifacts.get(slug) else {
        return not_found();
    };
    if workspace.is_empty() || a.workspace != workspace {
        let shown = readable(a, &workspace) && a.deleted_at.is_none();
        return if shown { forbidden() } else { not_found() };
    }
    if let Some(r) = refuse_if_gone(&s, a) {
        return r;
    }
    if a.state != "ready" {
        return not_found();
    }
    let chain = ensure_chain(&mut s, slug);
    let entries = &s.chains[&chain].entries;
    let n = entries.iter().position(|(x, _, _)| x == slug).unwrap() + 1;
    let head = entries.last().unwrap().0.clone();
    // A restore revises the head, whichever revision it copies: the limit is
    // the check that can refuse it.
    if let Err(r) = head_is(&s, &chain, &head) {
        return r;
    }
    let src = s.artifacts[slug].clone();
    let new_slug = generate_slug("art");
    let key = storage_key_for(
        &src.visibility,
        &src.region,
        &src.workspace,
        &new_slug,
        &src.filename,
    );
    let site = &src.url[..src.url.len() - src.slug.len() - 3];
    let (url, file_url) = (
        format!("{site}/a/{new_slug}"),
        format!("{site}/_storage/{key}"),
    );
    let now = s.now();
    s.created += 1;
    let mut copy = Artifact {
        slug: new_slug.clone(),
        url: url.clone(),
        file_url: file_url.clone(),
        markdown: crate::view::markdown(&src.filename, &src.content_type, &file_url, &url),
        created_at: rfc3339_nano(now),
        metadata: None,
        run: String::new(),
        note: format!("Restored v{n}"),
        chain: String::new(),
        revises: String::new(),
        upload_tok: String::new(),
        storage_key: key.clone(),
        share_token: String::new(),
        seq: s.created,
        // Its own clock on Free, as a push's (D11): never the source's.
        expires_at: free_plan(req).then(|| now + EPHEMERAL_LIFETIME),
        ..src.clone()
    };
    if copy.visibility == crate::store::SHARED_VISIBILITY {
        copy.share_token = crate::store::new_share_token();
    }
    if let Some(bytes) = s.objects.get(&src.storage_key).cloned() {
        s.objects.insert(key, bytes);
    }
    s.artifacts.insert(new_slug.clone(), copy);
    append(&mut s, &chain, &new_slug);
    Resp::json(201, &serialize_artifact(&s, &s.artifacts[&new_slug]))
}

/// `GET /v1/ledger_keys`: the ledger public keys, keyless (R-REV-16).
pub fn keys() -> Resp {
    let k = Signer::from_seed(&DEV_SEED).key();
    Resp::json(
        200,
        &Json::map([(
            "ledger_keys",
            Json::Arr(vec![Json::map([
                ("id", Json::str(&k.id)),
                ("public_key", Json::str(hex(&k.public))),
            ])]),
        )]),
    )
}
