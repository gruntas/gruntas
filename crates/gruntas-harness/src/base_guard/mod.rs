//! The guard `gruntas run pi`'s plugin hook ran before this unit, kept
//! whole (`origin/main` at 5d6726f2: its tooling guard, its paste guard and
//! the command-line reader they read with). pi's extension has no prompt,
//! so what its hook does not refuse runs: it refuses whatever this refused,
//! first and unchanged, and only then what gruntas's own guards add
//! (`crate::hook::guarded`). Nothing else uses it.

mod paste;
mod rules;
mod tooling;

/// Why the base refused a bash call `command` in a pi session of gruntas's
/// plugin (its `paste_guard::plugin_guard`): a paste-site upload or a bare
/// card link.
pub fn refusal(command: &str, cwd: &std::path::Path) -> Option<String> {
    paste::plugin_guard(command, cwd)
}
