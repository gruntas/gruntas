- **A delegated task starts from its own session's changes, never another
  session's in the same checkout.** The answer names the uncommitted changes
  it left out: another session's, those nobody can be told to have made, and
  a file deleted by a command. A submodule moved to another commit counts as
  a change like any other. A file two sessions both changed refuses the
  task until you commit yours, also when the other session ended before
  yours started and left its change uncommitted. A change the other
  session committed in that checkout since, on any branch, refuses nothing;
  one it stashed or discarded still does. The task starts from the checkout
  as it was when you asked, however long it waits for a machine: nothing
  changed or committed there meanwhile is in it. A person's own `gruntas -p
  --on` still sends the whole checkout.
- **Two backlog tasks started within a minute no longer share a branch.**
  A result's branch is named by the task's whole id, which `gruntas backlog`
  now lists.
