#!/usr/bin/env bash
# The ring relay (web/ring), archived for a release: the built worker.js and
# the wrangler.toml it deploys with, at the archive's root. One archive and
# its SHA-256, named by the version, beside the key origin's site:
#
#   dist-site/gruntas-ring_VERSION.tar.gz
#   dist-site/gruntas-ring_VERSION.tar.gz.sha256   (sha256sum's format)
#
# The hash is what gruntas/cloud deploys the relay at and nothing else (D3,
# R-TG-1): the relay holds @gruntas_bot's token, so whoever deploys it deploys
# these bytes or none. The archive is deterministic as scripts/keys_site.sh's
# is. RING_OUT names another directory (the bundle's test uses one); the
# directory is not emptied, so the key site's archive beside it stays.
#
# Needs node 22.18 or later, and nothing installed: the build is node's own.
set -euo pipefail
cd "$(dirname "$0")/.."

version="${1:?usage: scripts/ring_relay.sh VERSION}"
out="${RING_OUT:-dist-site}"
name="gruntas-ring_${version}.tar.gz"

node --no-warnings web/ring/build.mjs

mkdir -p "$out"
rm -f "$out/$name" "$out/$name.sha256"
epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
# GNU tar (the release runners'; gtar on macOS) for the sorted, time-fixed,
# owner-free form.
tar="$(command -v gtar || command -v tar)"
"$tar" --version 2>/dev/null | grep -q 'GNU tar' || { echo "ring_relay.sh: needs GNU tar (gtar on macOS)" >&2; exit 1; }
"$tar" --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner --mode='u=rw,go=r' --format=ustar \
  -cf - -C web/ring/dist worker.js wrangler.toml | gzip -n -9 >"$out/$name"
(cd "$out" && sha256sum "$name" >"$name.sha256")
echo "ring_relay.sh: $out/$name"
cat "$out/$name.sha256"
