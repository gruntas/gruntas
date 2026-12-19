- **The sleep watcher's `gdbus monitor` no longer outlives the daemon on
  Linux.** It is killed when the daemon ends, however it ends, and no
  longer inherits the daemon's open files, so a lock the daemon held is
  not held on after it by a left-over `gdbus` process.
