- **`gruntas providers share` ends at once when it is told to while
  Claude's sign-in runs on your own terminal.** Where no pseudo-terminal
  can be opened, a SIGTERM or SIGHUP used to wait until Claude Code
  exited; it is now passed on to it. The warning that a token may have
  been shown no longer misses one printed right after a URL, nor takes a
  line of dashes for one.
