- **A session started from your chat now gets on with the work.** In a
  project you authorized with `gruntas trust --chat`, it installs
  dependencies, checks types, fetches public pages and runs any other
  command without asking, on Claude Code and pi on Linux. Every command
  runs in a sandbox that shows it that project and the public internet,
  and none of your SSH keys, sign-ins, cloud logins, environment
  variables, other projects or local services. In your clone's git
  directory it can write only what a commit on its own branch needs, and
  a rebase it leaves unfinished is dropped when its turn ends.
  Where the sandbox can't be shown to be in force, nothing runs unasked,
  and the question says why: most often `socat` is not installed, or a
  remote's address in the clone holds a login. `gruntas trust --chat`
  tells you so beforehand. Your deny and ask rules hold as before. A
  command that names `gh`, or a push other than the session's own
  branch, still asks; a script that runs one does not, and fails, since
  the sandbox holds no login. On Codex, which can't be held this way,
  every command that needs allowing now asks, tests and builds included.
- **A message from your chat holds any session it reaches to the chat's
  limits for that turn.** MCP servers that gruntas starts as programs run
  outside the sandbox, so a session started from a chat no longer gets
  them, and neither does one you started at a terminal while it answers a
  chat message; ones reached over HTTP still ask. On Codex such a turn
  also asks before tests and builds. In these turns a command is no
  longer asked about only because it names the session's own directory.
- **Authorizing a project for your chat lasts 30 days.** `gruntas trust
  --chat` says what it allows and until when, `gruntas trust --list` shows
  when each ends, and running it again at a terminal renews it. One given
  before this release has no date, so it has ended: run it again in each
  project you start work in from your chat. A session already running when
  its authorization ends goes back to asking from its next turn.
- **`gruntas worktrees` looks inside no submodule where a session is at
  work,** or where one started from your chat has been: whether such a
  worktree has changes shows as `?` (`null` with `--json`). One a chat's
  session worked in is not removed or applied while it holds a repository
  of its own; the refusal says how to go on.
