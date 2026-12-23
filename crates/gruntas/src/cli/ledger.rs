//! `gruntas history` and `gruntas verify` (the artifact-revisions spec, D5,
//! D6, R-REV-33 to R-REV-35): a chain's ledger read off the registry, and
//! checked against the ledger keys this release pins, the bytes of every
//! revision that still stands, and the highest head this machine has
//! verified before.

use super::Ctx;
use super::agent::{new_client, slug_arg};
use crate::output;
use gruntas_api::slug::KIND_ARTIFACT;
use gruntas_api::{Error, fail};

const ARTIFACT: &str = "pass the artifact, like gruntas history art_...";

/// `gruntas history <artifact>`: the ledger, one row per revision; with
/// `--json`, the registry's export itself, which `gruntas verify --file`
/// takes back.
pub(crate) fn history(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
    let slug = slug_arg(KIND_ARTIFACT, args, "no_artifact", ARTIFACT)?;
    let export = new_client(ctx)?.revisions(&slug)?;
    let rendered = if ctx.format == output::Format::Json {
        output::encode(&export)
    } else {
        output::history::lines(&export).join("\n")
    };
    ctx.emit(&rendered)
}

#[cfg(feature = "harness")]
pub(crate) use full::verify;

/// Verifying is the full build's: the verifier is the crypto core's, which
/// the agent build does not link (R-OSS-7).
#[cfg(not(feature = "harness"))]
pub(crate) fn verify(_: &mut Ctx, _: &[String]) -> Result<(), Error> {
    Err(fail(
        "not_in_build",
        "gruntas verify is not in the agent build, which links none of the crypto core. Install a release, or build with --features harness",
    ))
}

#[cfg(feature = "harness")]
mod full {
    use super::*;
    use crate::output::problem::Problem;
    use crate::termclean::cell;
    use gruntas_api::heads::{self, Seen};
    use gruntas_client::revision::{self, Head, Ledger, Refused};
    use serde_json::{Value, json};

    /// The most an export read from a file may be: a thousand entries with
    /// their notes fit in a small fraction of it.
    const MAX_EXPORT: u64 = 64 << 20;

    /// The most one revision's bytes are read back for: what the registry
    /// says a revision weighs is not trusted to size a download.
    const MAX_REVISION_BYTES: u64 = 1 << 30;

    fn refused(r: Refused) -> Error {
        // A reason's words can carry what the export said (a key id): folded
        // to one terminal-safe row.
        let mut e = fail(
            "ledger_refused",
            format!("verification refused: {}", cell(&r.to_string())),
        );
        e.body.insert("reason".into(), json!(r.code));
        if let Some(n) = r.n {
            e.body.insert("revision".into(), json!(n));
        }
        e
    }

    fn unhex(s: &str) -> Option<[u8; 32]> {
        if s.len() != 64 || !s.is_ascii() {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(out)
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn read_export(path: &str) -> Result<Value, Error> {
        let io = |e: std::io::Error| fail("bad_file", format!("{path} cannot be read: {e}"));
        let meta = std::fs::metadata(path).map_err(io)?;
        if !meta.is_file() || meta.len() > MAX_EXPORT {
            return Err(fail(
                "bad_file",
                format!(
                    "{path} is not a ledger export: it is not a file, or is larger than {} MiB",
                    MAX_EXPORT >> 20
                ),
            ));
        }
        let raw = std::fs::read(path).map_err(io)?;
        serde_json::from_slice(&raw).map_err(|_| {
            fail(
                "bad_file",
                format!("{path} is not JSON. Pass what gruntas history <artifact> --json printed"),
            )
        })
    }

    /// `gruntas verify <artifact>`, or `gruntas verify --file ledger.json`
    /// with no network at all.
    pub(crate) fn verify(ctx: &mut Ctx, args: &[String]) -> Result<(), Error> {
        let file = ctx.f.file.trim().to_owned();
        let base = gruntas_api::base_url_for(ctx.f.dev, ctx.io.env);
        let mut checked_bytes = true;
        let (export, client) = if file.is_empty() {
            let slug = slug_arg(
                KIND_ARTIFACT,
                args,
                "no_artifact",
                "pass the artifact or a saved export, like gruntas verify art_... or gruntas verify --file ledger.json",
            )?;
            let client = new_client(ctx)?;
            (client.revisions(&slug)?, Some(client))
        } else if !args.is_empty() {
            return Err(fail("bad_argument", "pass an artifact or --file, not both"));
        } else {
            checked_bytes = false;
            (read_export(&file)?, None)
        };
        let mut ledger = Ledger::from_json(&export).map_err(refused)?;

        // Each revision that stands has its bytes read back from where the
        // registry says they are, and checked against what its entry signed.
        if let Some(client) = &client {
            for r in &mut ledger.revisions {
                let (Some(url), Some(md)) = (&r.url, &r.metadata) else {
                    continue;
                };
                let n = md.byte_size;
                if n > MAX_REVISION_BYTES {
                    return Err(Problem::new("revision_too_large", format!("{} says it is {n} bytes, more than the {} MiB verify reads back", cell(&r.slug), MAX_REVISION_BYTES >> 20))
                        .why(format!("Check the signatures and the history alone: save it with gruntas history {} --json > ledger.json", cell(&r.slug)))
                        .fix("Then verify the saved file", "gruntas verify --file ledger.json")
                        .into());
                }
                let bytes = client.get_blob(url, n + 1).map_err(|e| {
                    fail("revision_unreachable", format!("the bytes of {} could not be read, so the ledger is not verified: {}. {}", cell(&r.slug), cell(&e.code()), cell(&e.fix())))
                })?;
                r.bytes = Some(bytes);
            }
        }

        let home = gruntas_api::home::dir(ctx.io.env)?;
        let seen = match heads::seen(&home, &ledger.chain)? {
            None => None,
            Some(s) => Some(Head { n: s.n, hash: unhex(&s.hash).ok_or_else(|| fail("heads_unreadable", "the remembered head of this history is not a hash. Fix or remove revision-heads.json in gruntas's home"))? }),
        };
        // A release trusts the stand-in's public key only against a registry
        // that is not production.
        let development = gruntas_api::hosted_relay(&base).is_none();
        let verified = ledger
            .verify(&revision::pinned(development), seen)
            .map_err(refused)?;
        heads::remember(
            &home,
            &verified.chain,
            Seen {
                n: verified.head.n,
                hash: hex(&verified.head.hash),
            },
        )?;

        let short = &hex(&verified.head.hash)[..8];
        let deleted = if verified.tombstones > 0 {
            format!(" ({} deleted)", verified.tombstones)
        } else {
            String::new()
        };
        let keys = verified.key_ids.join(", ");
        let rendered = if ctx.format == output::Format::Json {
            output::encode(&json!({
                "ok": true,
                "data": {
                    "chain": verified.chain,
                    "revisions": verified.revisions,
                    "deleted": verified.tombstones,
                    "head": { "n": verified.head.n, "hash": hex(&verified.head.hash) },
                    "key_ids": verified.key_ids,
                    "bytes_checked": checked_bytes,
                }
            }))
        } else {
            let mut said = format!(
                "Verified {} revision{}{deleted}, head v{} {short}, signed by ledger {} {keys}",
                verified.revisions,
                if verified.revisions == 1 { "" } else { "s" },
                verified.head.n,
                if verified.key_ids.len() == 1 {
                    "key"
                } else {
                    "keys"
                },
            );
            if !checked_bytes {
                said.push_str(
                    "\nOffline: the signatures and the chain are checked, the bytes are not.",
                );
            }
            said
        };
        ctx.emit(&rendered)
    }
}
