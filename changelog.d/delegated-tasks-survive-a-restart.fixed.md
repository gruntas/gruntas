- **Restarting an agent's session no longer forgets the tasks it
  delegated.** `gruntas_collect` waits for, cancels and lands a task started
  before its gruntas-mcp was restarted, as it does any other, and with
  nobody there to ask, the server follows it and lands its result. A command
  `gruntas_run` ran on the same machine still ends with the gruntas-mcp that
  ran it, and now says so.
