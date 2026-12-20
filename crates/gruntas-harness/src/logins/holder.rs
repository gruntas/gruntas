//! The holder's side of a login copy (the login copy spec, R-LOGIN-6,
//! R-LOGIN-7): what this machine hands a machine that asked — each Claude
//! Code account's shared login from the credentials file's `logins`, and
//! each Codex account's login file, read here and nowhere else, only to
//! seal its bytes to the asking machine (`gruntas_client::logins::seal`).
//!
//! LC04 builds it. This is the one module that may read a Codex account's
//! login file (R-BACK-3 as the spec's D9 narrows it;
//! crates/gruntas/tests/codex_compliance.rs holds every other file to it).
