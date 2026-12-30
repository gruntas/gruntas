- **gruntas sees the Mac's Tailscale app where macOS holds its files
  back.** The App Store app keeps what gruntas reads in a folder that macOS
  may refuse to other programs; gruntas then took Tailscale for stopped and
  your sessions went by the relay. It now asks the app's own program, the
  one inside `/Applications/Tailscale.app`. When gruntas can't see
  Tailscale, `gruntas machines show`, `gruntas machines --json`
  (`tailscaleReason`) and a new line in `gruntas doctor` say why.
