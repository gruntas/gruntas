- **`gruntas machines` and `gruntas_machines` answer in seconds, however
  many sessions you have synced.** They read every session's record from
  the registry, one after another: well over a minute with 600 of them, so
  agents' calls timed out. They now read the session listing and one
  session a machine. A session counts for the machine holding it, else the
  one that published it.
- **`gruntas status --json` and `gruntas_status` leave out sessions the
  board hides by age,** a week past their last activity, and say how many
  they left out, instead of every session ever synced.
