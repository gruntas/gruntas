- **A machine starts up to 50 sessions a day from your chat, and you can
  change the number.** It was 20 and fixed. At a terminal on the machine,
  `gruntas config set chatStarts 100` sets it for that machine, from 1 to
  500; an agent, a script, the chat, a browser or a repository's config
  can't. `gruntas trust --chat` says the number in force, and so does the
  refusal once it is reached. A start that failed before anything ran and
  is tried again no longer counts twice, and a message delivered again
  while its session waits or runs is answered with that session. If the
  number in the config can't be read, the machine starts nothing from a
  chat until you set it again.
