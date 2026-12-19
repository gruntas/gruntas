- **Work started from a chat runs under tight limits, in repos you let
  in.** Run `gruntas trust --chat` at a terminal, in a repo's clone, to
  let chat messages start sessions there. The setting is kept on this
  machine, never in the repo, and a clone doesn't carry it;
  `gruntas trust --chat --revoke` takes it back, and `gruntas trust
  --list` marks the repos that take sessions from a chat. A session
  started from a chat runs on the safe profile only, never the repo's
  allow rules, and only on a machine with an OS sandbox (Linux today).
  It can't start more sessions, and at most 20 start from a chat each
  day. The Telegram assistant can now start work this way, from your
  message's own words. `gruntas config set start ask|go` sets whether a
  start asks first; Go ahead can only be set at a terminal.
