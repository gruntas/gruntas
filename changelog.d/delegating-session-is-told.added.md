- **The session that delegated a task is told when it ends.** Done, not
  done, failed or lost, a pi or Claude Code session with gruntas's plugin,
  or one gruntas runs, gets a message with what came of the task, which
  starts a turn when it is idle, so nothing has to wait or poll. It is told
  once: not when it collected the end itself, unless that `gruntas_collect`
  was cancelled or cut off before it answered, and when it is back if it was
  away. Backlog tasks are told the same way. A Codex session has to collect.
