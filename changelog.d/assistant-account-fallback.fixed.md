- **The assistant keeps running when its account's login expires.** A
  brief, triage or chat run whose account turns out to be signed out now
  runs on your next ready account of the same kind (in `rolloverOrder`'s
  order when you set one), instead of failing until you notice. When no
  account can run it, the error names the account and the command that
  signs it in again (`gruntas connect <account>`), not Claude Code's own
  `claude auth login`, which signs in a different account.
