//! The target's side of a login copy (the login copy spec, D8,
//! R-LOGIN-10): each login received installed whole or not at all — a
//! Claude Code login into the credentials file's `logins`, marked
//! received; a Codex login written as the account's login file, 0600,
//! replaced by rename.
//!
//! LC04 builds it. This is the one module that may write a Codex account's
//! login file (R-BACK-3 as the spec's D9 narrows it;
//! crates/gruntas/tests/codex_compliance.rs holds every other file to it).
