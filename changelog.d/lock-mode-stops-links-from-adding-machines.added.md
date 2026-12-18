- **Lock mode stops links from adding machines.** At a terminal,
  `gruntas config set join code` turns it on for every one of your
  machines: only a code or your ssh adds one. `gruntas config set join
  link` lifts it. Removing the machine that set it keeps it on, and a
  machine you add while it is on is locked from its first start.
