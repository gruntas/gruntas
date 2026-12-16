- **A task on another machine can edit files when you ask it to.** `gruntas
  -p --on studio --permission-mode acceptEdits` writes in the worktree made
  for the task, where every edit was denied on a machine in the default
  mode. With no flag, your settings' `defaultMode` goes with the task, and
  a task an agent delegates takes its session's mode. A task from another
  of your machines never runs looser than `acceptEdits`: it edits and
  publishes files of its own worktree; commands still need an allow rule
  there. To hold a machine back, set it to `plan` or give it an `Edit` ask
  rule. A teammate's task always runs in the shared machine's own mode. The
  machine that runs the task needs this release.
