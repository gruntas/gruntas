- **Over ssh, gruntas no longer says a signed-in account isn't.** macOS
  closes the Keychain to an ssh session, so `gruntas server status`,
  `gruntas doctor` and `gruntas providers list --check` called a Claude
  account "not signed in" while your other machines saw it ready. While the
  server runs on a machine set up to sync, all three now say what it sees,
  and add one line when this shell reads an account otherwise, such as
  "This shell can't read the Keychain · the server can". Their JSON gains
  `accountsSeenBy`: `server`, or `shell` when the answer is this shell's
  own.
