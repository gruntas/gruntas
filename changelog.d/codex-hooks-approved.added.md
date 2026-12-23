- **Codex runs gruntas's own hooks as soon as the plugin is installed or
  updated, with nothing to approve.** Setup, `gruntas upgrade` and the
  auto-upgrade now trust the gruntas plugin's hooks through Codex's own
  config write, so Codex sessions register with gruntas without a
  `/hooks` trip, per account and after each update. Only hooks Codex
  reports as the gruntas plugin's are trusted: another plugin's, your
  own, and one you disabled keep their state. Setup's Codex line says
  `hooks approved`, or points to `/hooks` when Codex can't be asked. A
  launch still writes nothing into an account.
