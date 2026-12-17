- **`gruntas setup` reads like the rest of the CLI.** Its first line says
  what it found and how many sessions, every line keeps to 72 columns, and
  it ends on one next step with the command alone under it. The question a
  root user or a container gets, "Start the gruntas server here?", is an
  ordinary yes/no: Enter means no, Esc or Ctrl-C cancels and changes
  nothing, and off a terminal it is a no. An agent piping a code in is told
  `gruntas setup --code-stdin` on its own line.
