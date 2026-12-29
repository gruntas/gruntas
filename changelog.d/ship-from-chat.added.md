- **Ship a pull request from Telegram.** A finished task's message has
  `[Ship]`, and "ship it", "merge it" or the like does the same. gruntas asks
  for Face ID on one message that says what would be merged: the pull
  request, its target, how much changes, the head commit, and what was added
  since you first saw it. Then it waits for the checks, merges exactly that
  commit with your own `gh` sign-in, never past the branch's rules, and says
  so once. No tap or typed word merges anything. "Why isn't it merged?" now
  answers with where the pull request stands instead of going to the session.
- **`gruntas trust --ship-check <command>`** sets, at a terminal, the command
  that makes a repository's missing checks pass (`make signoff`, say). This
  machine runs it on the approved commit before it merges, as you and outside
  any sandbox. `--ship-check off` takes it back.
