- **`gruntas providers copy --from <machine>` fetches the Claude Code
  and Codex accounts another of your machines has and this one lacks.**
  It makes each missing account as `providers add` would, fills one
  that isn't signed in here, refreshes a Claude account an earlier copy
  installed, and never touches one you signed in here yourself, one
  whose sign-in check doesn't answer, or one whose vendor CLI isn't
  found here. A Claude account comes across once it has been shared on
  the other machine; a Codex account's login file is copied as is,
  0600, and once it reads as signed in a later copy leaves it alone.
  The other machine answers without asking, and only another machine
  on your own verified list: never a browser device or a removed
  machine. It waits up to a minute, then says the other machine didn't
  answer; an answer that doesn't check out writes nothing; an account
  that can't be installed is named, with nothing of it left behind; and
  when there are more logins than fit one answer, running it again
  fetches the rest.
