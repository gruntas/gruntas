- **One memory across your machines, and `gruntas memory` to read it.**
  gruntas keeps a memory of short notes: one list that applies
  everywhere, and one per project, which every clone and worktree of a
  repository shares and a renamed repository keeps. It is one record
  sealed to your machines, which the registry carries and cannot read.
  Each machine keeps its last good copy and refreshes it every minute.
  After you remove a machine, the next machine to refresh seals your
  memory under the new key, so the removed machine can't read anything
  saved later, and no note a remaining machine had read is lost.
  `gruntas memory` prints the everywhere list and this project's, each
  note with its id and date, and `--json` returns them as data. Agents
  can't save notes yet: that comes in a later release.
