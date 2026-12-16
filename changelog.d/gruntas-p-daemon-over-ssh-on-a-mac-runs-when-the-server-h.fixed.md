- **`gruntas -p --daemon` over ssh on a Mac runs when the server has a ready
  account.** macOS closes the Keychain to an ssh shell, so it refused with
  "no account is ready" while the server could run the turn. With a bare
  `--model opus` and several accounts, it uses the session's or your
  default one, else name it: `--model <account>/opus`.
