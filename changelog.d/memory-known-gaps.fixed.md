- **Your agents' memory loads in every clone.** A session now starts with
  its project's notes in a fresh clone whose remote only git can work out
  (an `insteadOf` shorthand, an `includeIf` file), where they used to load
  only after the first save there. A repository whose remote you removed no
  longer loads the old project's notes. Both need the gruntas server
  running as the session starts.
- **Codex's sub-agents can't change your memory.** They are refused, as
  Claude Code's are; the agent you talk to saves. Codex may ask you to
  review the plugin's hooks again after the upgrade.
- **A note refused for a secret is no longer sent to your phone first.**
  With the `permissions` setting on, an agent's prompt to save a note in
  which gruntas finds a secret is not held for your phone; the session asks
  you itself, and the save is refused.
- **Memory refuses more notes with a password in them.** For example "the
  password is set to …", "the password for http://… is …", a password in
  square brackets, and a URL's password with a `/` in it.
