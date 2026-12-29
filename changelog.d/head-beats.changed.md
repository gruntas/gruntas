- **A machine's heartbeat now vouches for its list of sessions.** Each
  machine wrote that whole list again every ten seconds only to show it
  was still current. Its signed heartbeat now says which version is
  current, so a later release can write the list only when it changes.
  Update every machine to this release before that one.
