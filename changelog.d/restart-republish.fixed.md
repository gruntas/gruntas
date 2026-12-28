- **A machine whose server restarts no longer rewrites every session it
  ever hosted.** Its sessions' status records are written again only
  where something changed while it was down, instead of all of them at
  once.
