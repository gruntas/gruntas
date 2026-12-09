Install gruntas on this machine: run
  curl -fsSL https://gruntas.com/install | bash
and follow what it prints. When it shows a link or asks for a code,
show me that exactly as printed and wait for me. Don't use sudo or
edit config files yourself.

The installer ends in `gruntas setup`, which finds Claude Code, Codex and pi, adds gruntas to each, and prints one link to sign in. If it exits 3, it is waiting on a person: show the line after `→` as printed, then do what its `Agent:` line says (run `gruntas setup` again, or pipe the code the person gives you to `gruntas setup --code-stdin`). To add a machine, the person runs `gruntas machines add <host>` in a terminal, or pastes the prompt above on the new machine and gives you the code their other machine shows. Never read a code off an existing machine.
