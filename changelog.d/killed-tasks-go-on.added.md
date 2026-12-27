- **A delegated or backlog task that is killed goes on by itself, once.**
  When its process, or the agent in it, is killed for memory or by a
  signal, gruntas starts it again in the same worktree and session once its
  machine has the memory for it, told what happened. With no room there for
  two minutes, another of your machines that has some takes it from where it
  stopped, and its result still lands where you asked for it. Killed a
  second time, it is lost, and says so once. A command `gruntas_run` started
  is not run again.
