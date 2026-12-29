- **When one of your machines dies, its backlog tasks go on on another, and
  you hear about it once.** A machine not heard from for 5 minutes, that did
  not say it was going to sleep, has its backlog tasks taken over by your
  other machines, each once and from the start, where one has room, a clone
  and what the task needs. One Telegram message names the machine, how many
  tasks moved and where, and any that could not, with why. If the machine
  that took a task over dies too, the task is lost, and is not started again.
  A machine that comes back stops its own copy within a minute, keeps what
  that did on the branch `gruntas/backlog/<id>-copy`, and never writes over
  the other's result. One that is asleep, or whose server alone is stopped,
  keeps its tasks. `gruntas backlog show` says what a task on an offline
  machine waits for. A task running on a gruntas older than this one is not
  taken over: update your machines.
- **After a restart with no network yet, tasks wait for it.** A killed
  backlog task comes back once the registry is reached, and a machine that is
  offline itself no longer takes the machine it sent a task to for gone.
- **Your machines tell the registry one new thing: whether they are working.**
  Each announcement carries one bit in the clear, never what runs, so that
  the registry can tell you when all your machines are gone and one of them
  was at work.
