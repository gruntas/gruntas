- **A delegated task's answer no longer ends with a note about a status
  report.** Claude Code sessions that gruntas starts itself, delegated
  tasks among them, have no `gruntas_report` tool. The plugin's Stop hook
  used to ask them to call it anyway, and their final answer, which is
  the task's result, ended by saying they couldn't. The hook now skips
  that reminder in those sessions. Your own sessions are reminded as
  before.
