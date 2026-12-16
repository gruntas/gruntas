- **A sandboxed gruntas that can't restart the server says so.** When launchd
  or systemd has stopped the server, the next gruntas command starts it again,
  but a sandbox such as Claude Code's on a Mac refuses that, and gruntas said
  nothing. It now prints one line on stderr: "The server is down. Run in a
  terminal: gruntas doctor --fix", or, to an agent, to call the MCP tool
  `gruntas_doctor`, which runs outside the sandbox. A restart launchd or
  systemd refused no longer counts as one, so the next gruntas you run outside
  the sandbox brings the server back at once instead of up to 10 minutes
  later.
