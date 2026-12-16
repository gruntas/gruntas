- **After an upgrade, the running server moves onto the new release by
  itself.** Once `gruntas upgrade` (or another machine's auto-upgrade
  swap) has replaced its binary, a server that never exits idle restarts
  onto the new release after half a minute with nothing running in it.
  This happens at any hour and whatever auto-upgrade is set to. A running
  turn is never cut short. `gruntas upgrade` ends with "✓ Server running
  2026.12.NN", or "! Server restarts when its 2 turns finish".
