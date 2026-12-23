- **T3 Code runs on your gruntas accounts by itself.** Open T3 Code on a
  machine with gruntas, whichever came first, and its own Claude and
  Codex entries run through gruntas on the accounts plain `claude` and
  `codex` use, with your other Claude Code and Codex accounts beside them
  by name. They follow `gruntas connect`, `gruntas providers rename` and
  `gruntas providers remove`. What you change in T3 Code stays yours: an
  entry with a binary path of its own is left alone, and one you delete,
  disable or rename stays that way. `gruntas setup status` says how it
  stands, and `gruntas setup remove` puts T3 Code back as it was. Without
  gruntas, its entries start plain Claude Code and Codex.
- **`gruntas t3` is now an older name for `gruntas setup`.** It no longer
  prints values to copy into T3 Code, and entries you added from them are
  moved over.
- **`gruntas run --passthrough` starts an account that isn't signed in.**
  The harness answers for itself, so T3 Code's own sign-in works through
  gruntas. An API-key account whose key isn't set is still refused, with
  the variable to set.
