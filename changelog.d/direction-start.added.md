- **Work started from another machine gets its own worktree, rollover
  and an account with room.** `gruntas sessions new --on` now starts in
  a fresh worktree on its own branch from the project's default branch
  as `origin` has it now, with rollover on, on that machine's own ready
  account with the most usage left and on the model you asked for, never
  an account at its limit. Its questions wait for you however long you
  take, instead of being refused after a minute. `gruntas config set
  harness claude|codex|pi` names the harness sessions started from a
  sentence run on.
