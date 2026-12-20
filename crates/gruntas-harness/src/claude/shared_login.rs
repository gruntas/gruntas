//! Claude Code launched on a shared login (the login copy spec, D3,
//! R-LOGIN-4): an account whose login another of the person's machines
//! handed this one is launched, checked for readiness and asked its auth
//! status with that login in Claude Code's own token variable; every other
//! Claude Code launch clears the variable, so one exported in a shell never
//! applies to an account.
//!
//! LC03 builds it. This is the one module of the Claude backend that may
//! name that variable (R-BACK-2 as the spec's D9 narrows it;
//! crates/gruntas/tests/claude_compliance.rs holds every other file to it).
