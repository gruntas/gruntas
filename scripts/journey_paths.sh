#!/usr/bin/env bash
# Does a change touch onboarding? Reads changed files, one a line, on stdin
# and prints `true` when one of them is on a path the journey guards (D19:
# setup, server, pairing, names, install, upgrade), else `false`. journey.yml's
# `changes` job asks it; scripts/journey_paths_test.sh holds it to examples.
# `--patterns` prints the list.
set -euo pipefail

patterns='
^\.github/workflows/journey\.yml$
^scripts/journey_
^scripts/install\.sh$
^npm/(cli|mcp)/
^crates/gruntas/src/cli/(setup|first_run|accept|auth|journey|add_link)\.rs$
^crates/gruntas/examples/journey_browser\.rs$
^crates/gruntas/src/cli/(server|server_on|host|status|doctor|health|mod)\.rs$
^crates/gruntas/src/cli/(way_a|enrol|pairing|chain|devices|cluster|origin)\.rs$
^crates/gruntas/src/cli/(machine|rename|board)\.rs$
^crates/gruntas/src/cli/upgrade(\.rs$|/)
^crates/gruntas/src/(mcp|bin/gruntas-mcp)\.rs$
^crates/gruntas-api/src/(autoupgrade/|login\.rs$|home\.rs$)
^crates/gruntas-client/src/(enrol|pairing_join|sync/join)\.rs$
^crates/gruntas-core/src/(enrol|pairing.*|machine_names|device_chain|store/joined|add_link|add_machine|approval)\.rs$
^crates/gruntas-devregistry/src/
^crates/gruntas-harness/src/daemon/
^crates/gruntas-harness/src/sync/(announce|introduce|add_link|machine_names|renames|joins|join_requests|hosts|fleet|fleet_view|tailscale|release|upgrades)\.rs$
'
patterns=$(printf '%s' "$patterns" | sed '/^$/d')

if [ "${1:-}" = --patterns ]; then
  printf '%s\n' "$patterns"
  exit 0
fi
if grep -E -- "$patterns" >&2; then echo true; else echo false; fi
