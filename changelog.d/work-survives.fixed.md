- **Work you started from a sentence survives a restart, a reboot, a crash
  or a hang.** A session that was running when Gruntas stopped goes on in
  its own worktree, on its branch, once Gruntas is back, and the chat (or
  wherever you asked) says so. One that goes quiet for 15 minutes is
  interrupted and goes on too; a long command still at work, or a question
  waiting for you, is not quiet. If it fails again, you get one message
  with why and a Try again button. A queued start keeps its sentence and
  begins when there is room, and a question open at the restart still takes
  your answer. A session you stopped stays stopped. Before, a restart ended
  the work, and a reboot forgot it.
- **What Gruntas keeps about these sessions and the chat now lives in
  `daemon/` in its home** (`~/.gruntas`), where a reboot does not clear it.
  It is moved there the first time the server starts after you upgrade.
