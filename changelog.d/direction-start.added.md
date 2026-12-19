- **Work started from another machine gets its own worktree, rollover
  and an account with room.** `gruntas sessions new --on` now starts in
  a fresh worktree on its own branch from the project's default branch,
  with rollover on, on that machine's own ready account with the most
  usage left, never one at its limit. `gruntas config set harness
  claude|codex|pi` names the harness sessions started from a sentence
  run on.
