- **A delegated task starts from its own session's changes, never another
  session's in the same checkout.** The answer names the uncommitted changes
  it left out, and a file two sessions both changed refuses the task until
  you commit yours. A person's own `gruntas -p --on` still sends the whole
  checkout.
- **Two backlog tasks started within a minute no longer share a branch.**
  A result's branch is named by the task's whole id, which `gruntas backlog`
  now lists.
