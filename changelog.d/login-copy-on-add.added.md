- **Adding a machine offers to copy your accounts to it.** Joining with
  a code (`gruntas setup`, or bare `gruntas`) ends by asking "Copy your
  accounts from <machine> to this machine? [Y/n]", and on a yes, or
  Enter, runs `gruntas providers copy --from` the machine that added it
  and prints what came across. `gruntas machines add <host>` asks on the
  machine you run it on, once the new machine has joined, and runs the
  copy there over the same ssh; its joining lines are as they were. With
  no terminal (an agent's `gruntas setup --code-stdin`, or way A run by
  an agent) the copy runs without the question. A Claude account that
  isn't shared on the other machine is named with the hint to run
  `gruntas providers share` there, and its Codex accounts come across
  all the same. A copy that fails never undoes the add: the machine
  stays added, and the lines say to run `gruntas providers copy --from
  <machine>` to try again (over ssh on the new machine, after `gruntas
  machines add`). A machine with no logins to share says so, as no
  failure.
