- **A delegated task names your machine by the name you gave it.**
  `gruntas -p --on` and `gruntas_delegate` used to print the name a
  machine joined with, such as `DESKTOP-RC87616.localdomain`, even after
  you named it. The route line, refusals, failures and results now use
  its handle, and "you asked for" repeats what you typed. A pin by the old
  name still reaches the machine. The JSON keeps the old name in
  `chain_name`.
