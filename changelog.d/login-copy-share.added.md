- **`gruntas providers share` makes your Claude Code accounts ones your
  other machines can copy.** For each Claude account with no shared
  token (or each one you name, which gets a new one), it says which
  account is signing in, then runs Claude's own `claude setup-token`
  with that account's config directory: one browser approval each. The
  sign-in URL and its prompts reach your terminal. On macOS and Linux
  the token is kept off it, except when no pseudo-terminal can be
  opened: then, as on Windows, Claude shows the token and you paste it
  at a prompt that doesn't echo. gruntas keeps it in its credentials
  file, and an account whose sign-in fails or is cancelled keeps what
  it had and is named in the summary; when none became shareable the
  command exits 1. Sharing again an account whose token came from
  another machine keeps it running on the new token. A machine that
  copies a shared account runs it on that token, the designated
  assistant's runs included; one whose token Claude refuses says to
  share it again on the machine it came from. Every other Claude Code
  launch clears Claude Code's token variable, so one exported in your
  shell never applies to an account. It needs a terminal, and says so
  without one.
