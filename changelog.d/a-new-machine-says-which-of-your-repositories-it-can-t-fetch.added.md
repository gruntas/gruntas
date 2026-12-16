- **A new machine says which of your repositories it can't fetch.** Its
  server tries up to five of the adding machine's trusted repositories
  with `git ls-remote`, never asking for a password, and the join and
  `gruntas machines` say "! studio can't fetch acme/app yet" for one it is
  refused. The join waits at most five seconds more for it, and succeeds
  either way. It is tried again after five minutes, then ever more rarely
  up to once a day, and whenever the server starts. One the new machine
  has a trusted clone of isn't checked, and between machines that reach
  each other over Tailscale a refusal isn't mentioned: there, the history
  already comes from the machine that sent the task.
