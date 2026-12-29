- **Release and deploy from Telegram, after the merge.** The message that says
  a pull request merged has a button for each step you named for its
  repository, like `[Deploy]` and `[Release]`; "deploy it", "release it" or a
  step's own name does the same. Each run asks for Face ID, on one message
  that names the step, the repository, the commit and what was merged since
  the step last ended well. Then it runs once, one step at a time for a
  repository, and says when it started and how it ended: with its last lines
  and `[Try again]` when it failed.
- **`gruntas trust --ship-step <name>=<command>`** names a step, at a terminal
  (`--ship-step deploy='make deploy'`, say). This machine runs it on the
  approved commit of the default branch, in a clean checkout, as you and
  outside any sandbox. A step that starts a GitHub workflow can print the
  run's link, and the chat then says when that run ends. What a step leaves
  running, like a server it restarted, goes on after it. `--ship-step
  deploy=off` takes it back, and `gruntas trust --list` shows them.
