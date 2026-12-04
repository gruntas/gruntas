#!/usr/bin/env bash
# The key origin's site (web/keys), archived for a release: the built files at
# the archive's root, and the two headers files (_headers for keys.gruntas.com,
# _headers.development for keys.gruntas.localhost) beside them, exactly as they
# are served. One archive and its SHA-256, named by the version:
#
#   dist-site/gruntas-keys_VERSION.tar.gz
#   dist-site/gruntas-keys_VERSION.tar.gz.sha256   (sha256sum's format)
#
# The hash is what the deploy of keys.gruntas.com is held to (D3, D12, BRD-6):
# whoever serves the site serves these files or none. The archive's own bytes
# are deterministic (sorted names, the tagged commit's time, no owner), so the
# same files hash the same wherever they are archived.
#
# Needs the module (`make wasm-pkg`) and web/keys' packages (`npm ci`); the
# release workflow's `site` job does both first.
set -euo pipefail
cd "$(dirname "$0")/.."

version="${1:?usage: scripts/keys_site.sh VERSION}"
out=dist-site
name="gruntas-keys_${version}.tar.gz"

(cd web/keys && npm run build)

rm -rf "$out" && mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
cp -R web/keys/dist/. "$stage/"
cp web/keys/_headers web/keys/_headers.development "$stage/"

epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
# GNU tar (the release runners') for the sorted, time-fixed, owner-free form.
tar --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner --mode='u=rwX,go=rX' --format=ustar -cf - -C "$stage" $(cd "$stage" && ls | sort | tr '\n' ' ') | gzip -n -9 >"$out/$name"
(cd "$out" && sha256sum "$name" >"$name.sha256")
echo "keys_site.sh: $out/$name"
cat "$out/$name.sha256"
