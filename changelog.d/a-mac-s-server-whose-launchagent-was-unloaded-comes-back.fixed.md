- **A Mac's server whose LaunchAgent was unloaded comes back.** If no
  server answers and launchd no longer has the agent loaded, the next
  `gruntas` command loads it again. Before, the machine stayed silent
  until `gruntas server install`.
