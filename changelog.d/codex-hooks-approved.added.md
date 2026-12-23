- **Codex runs gruntas's own hooks as soon as the plugin is installed or
  updated, with nothing to approve.** Setup, `gruntas upgrade` and the
  auto-upgrade now trust the gruntas plugin's hooks through Codex's own
  config write, so Codex sessions register with gruntas without a
  `/hooks` trip, per account and after each update. Only hooks Codex
  reports as the gruntas plugin's are trusted: another plugin's, your
  own, and one you disabled keep their state. Setup's Codex line says
  `hooks approved`, or, when Codex can't be asked or lists none of them,
  `hooks not approved: type /hooks in Codex`, and setup goes on. A build
  from source updates the plugin from whichever marketplace is named
  `gruntas`, so its `gruntas upgrade` leaves the hooks to `/hooks`. Asking
  Codex starts its app-server, which creates Codex's own state files in
  that home on first start, as `codex` itself does. A launch still writes
  nothing into an account.
