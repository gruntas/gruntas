- **`gruntas providers share` makes your Claude Code accounts ones your
  other machines can copy.** For each Claude account with no shared
  token (or each one you name, which gets a new one), it says which
  account is signing in, then runs Claude's own `claude setup-token`
  with that account's config directory: one browser approval each. The
  sign-in URL and its prompts reach your terminal; the token never does.
  gruntas keeps it in its credentials file, and an account whose
  sign-in fails or is cancelled keeps what it had and is named in the
  summary. A machine that copies a shared account runs it on that
  token; every other Claude Code launch clears Claude Code's token
  variable, so one exported in your shell never applies to an account.
  It needs a terminal, and says so without one.
