- **`gruntas machines` says which machines are too old to upgrade
  themselves.** A machine that runs a release older than 2026.12.18, the
  first release with auto-upgrade, can't switch it on by itself. It now
  gets one line under it: older than auto-upgrade, and what to run on it,
  `gruntas upgrade` and then `gruntas server restart`. After that,
  auto-upgrade keeps it current. `--json` is unchanged: such a machine
  still reads `autoUpgrade: null`.
