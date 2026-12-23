//! The highest head of each revision chain this machine has verified
//! (artifact-revisions spec, D6, R-REV-35): `revision-heads.json` in
//! gruntas's home, never in a working directory. A later ledger that is
//! shorter than a remembered head, or does not carry the same entry at its
//! number, is refused by the verifier (`head_older`, `head_forked`); this
//! file is what it is given to compare with.
//!
//! One lock, one write path, as the credentials file has: a read-modify-write
//! under `revision-heads.lock`, replaced by rename. A file that cannot be
//! read is an error, never "nothing seen": forgetting the heads would let a
//! rolled-back ledger pass.

use crate::creds;
use crate::error::{Error, fail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE: &str = "revision-heads.json";

/// A chain's head as remembered: its number and its entry's hash, in hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub n: u32,
    pub hash: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Heads {
    chains: BTreeMap<String, Seen>,
}

fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn broken(m: String) -> Error {
    fail(
        "heads_unreadable",
        format!(
            "{m}. It holds the revision heads this machine has verified, so verify refuses to go on without it. Fix or remove it, knowing that removing it forgets them"
        ),
    )
}

/// The head remembered for `chain`, if any.
pub fn seen(home: &Path, chain: &str) -> Result<Option<Seen>, Error> {
    let heads: Heads = creds::read(&path(home)).map_err(broken)?;
    Ok(heads.chains.get(chain).cloned())
}

/// Remembers `head` for `chain` when it is higher than the one kept. A
/// head the verifier accepted against what was seen is never lower or
/// different at a number already seen, so higher is all there is to keep.
pub fn remember(home: &Path, chain: &str, head: Seen) -> Result<(), Error> {
    let p = path(home);
    let _lock = creds::lock(&p).map_err(broken)?;
    let mut heads: Heads = creds::read(&p).map_err(broken)?;
    if heads.chains.get(chain).is_some_and(|s| s.n >= head.n) {
        return Ok(());
    }
    heads.chains.insert(chain.to_owned(), head);
    creds::write(&p, &heads).map_err(broken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gruntas-heads-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_head_is_kept_and_only_ever_raised() {
        let d = dir("raise");
        assert_eq!(seen(&d, "chn_a").unwrap(), None);
        remember(
            &d,
            "chn_a",
            Seen {
                n: 3,
                hash: "aa".into(),
            },
        )
        .unwrap();
        remember(
            &d,
            "chn_a",
            Seen {
                n: 2,
                hash: "bb".into(),
            },
        )
        .unwrap();
        assert_eq!(
            seen(&d, "chn_a").unwrap(),
            Some(Seen {
                n: 3,
                hash: "aa".into()
            })
        );
        remember(
            &d,
            "chn_a",
            Seen {
                n: 4,
                hash: "cc".into(),
            },
        )
        .unwrap();
        remember(
            &d,
            "chn_b",
            Seen {
                n: 1,
                hash: "dd".into(),
            },
        )
        .unwrap();
        assert_eq!(seen(&d, "chn_a").unwrap().unwrap().n, 4);
        assert_eq!(seen(&d, "chn_b").unwrap().unwrap().n, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unreadable_file_is_an_error_not_an_empty_memory() {
        let d = dir("broken");
        std::fs::write(d.join(FILE), "{not json").unwrap();
        assert_eq!(seen(&d, "chn_a").unwrap_err().code(), "heads_unreadable");
        assert_eq!(
            remember(
                &d,
                "chn_a",
                Seen {
                    n: 1,
                    hash: "aa".into()
                }
            )
            .unwrap_err()
            .code(),
            "heads_unreadable"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
