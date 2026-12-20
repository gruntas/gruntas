- **`gruntas providers copy --from <machine>` fetches the Claude Code
  and Codex accounts another of your machines has and this one lacks.**
  It makes each missing account as `providers add` would, fills one
  that isn't signed in here, refreshes one an earlier copy installed,
  and never touches one you signed in here yourself. A Claude account
  comes across once it has been shared on the other machine; a Codex
  account's login file is copied as is, 0600. The other machine
  answers without asking, and only another machine on your own
  verified list: never a browser device or a removed machine. It
  waits up to a minute, then says the other machine didn't answer;
  an answer that doesn't check out writes nothing; and an account that
  can't be installed is named, with nothing of it left behind.
