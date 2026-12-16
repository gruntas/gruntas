- **Adding a machine ends with whether it can take work.** After
  `gruntas machines add <host>`, or a join with a code, the second line is
  "✓ Ready for work · Claude Code signed in" only when the new machine's
  own server sees a signed-in account that isn't at its usage limit, and
  your other machines can see that server. Otherwise it is `!`, why, and
  the one command that fixes it, such as `ssh -t ada@studio gruntas
  connect`. Nothing is run on your accounts to check.
