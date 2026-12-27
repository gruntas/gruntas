- **A delegated task keeps running when the server or the session that
  asked for it ends.** Each task, one from another of your machines, one
  `gruntas_delegate` runs here, and each backlog task, now has a process of
  its own, on Linux in a systemd scope beside the server's. Stopping,
  restarting or killing the server leaves it running, the machine that sent
  it goes on waiting for it, and the server that starts next follows it.
  When it ends, what its commands left running in the background is stopped
  too where it had a scope, and runs on where it had none, as on macOS.
  `gruntas_collect` finds a task that ran on this machine after its
  gruntas-mcp restarted. A teammate's task still runs in the server of the
  machine they share.
