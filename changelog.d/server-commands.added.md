- **`gruntas server commands on` lets tasks from your own machines run
  commands on a machine with nobody asked.** It is off until you turn it on
  at a terminal of that machine, which tells you the risk first: any agent
  session on any of your machines can then run any command there, as you.
  That machine's deny rules still hold, except those in a repository's
  `.claude/settings.local.json`, which a task's worktree lacks, and
  teammates' tasks and phones are not let by it. In `plan` mode, the
  machine's or the asking session's, a task still runs none, and one that
  stays on the machine is refused before it starts. Until then a task that
  will run commands is refused before it starts, naming that command,
  where it used to start and have every command refused. One that stays on
  the machine runs all the same where the directory's own mode asks nobody,
  or an allow rule for every command (`Bash`) is in your own settings or
  committed in the repository's; a rule for some commands, or one only in
  `.claude/settings.local.json`, is not enough. `gruntas_delegate`
  takes a task to run commands unless told `commands: false`, and
  `gruntas -p --on` unless given
  `--permission-mode acceptEdits`, `plan` or `default`. `--on` this
  machine is held to it too: `--permission-mode bypassPermissions` there
  now gives a task `acceptEdits` at most until you let commands, unless
  the directory's own mode already asks nobody.
