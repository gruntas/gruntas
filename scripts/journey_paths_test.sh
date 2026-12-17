#!/usr/bin/env bash
# The dry run of journey.yml's path filter: file lists through
# scripts/journey_paths.sh, the same list the workflow asks, with no runner.
set -euo pipefail
cd "$(dirname "$0")/.."
failed=0

# expect <true|false> <what> <file…>
expect() {
  local want=$1 what=$2 got
  shift 2
  got=$(printf '%s\n' "$@" | scripts/journey_paths.sh 2>/dev/null)
  if [ "$got" = "$want" ]; then
    echo "ok    $want  $what"
  else
    echo "FAIL  $got, wanted $want  $what: $*"
    failed=1
  fi
}

expect true "setup" crates/gruntas/src/cli/setup.rs
expect true "server: its service file" crates/gruntas-harness/src/daemon/service.rs
expect true "server: the announcer" crates/gruntas-harness/src/sync/announce.rs
expect true "pairing" crates/gruntas-core/src/pairing_code.rs
expect true "way A" crates/gruntas/src/cli/way_a.rs
expect true "names" crates/gruntas-core/src/machine_names.rs
expect true "install" scripts/install.sh
expect true "upgrade" crates/gruntas/src/cli/upgrade/auto.rs
expect true "upgrade: the policy" crates/gruntas-api/src/autoupgrade/policy.rs
expect true "the journey itself" scripts/journey_run.sh
expect true "the add link on the new machine" crates/gruntas/src/cli/add_link.rs
expect true "the add link on the adding machine" crates/gruntas-harness/src/sync/add_link.rs
expect true "the journey's browser" crates/gruntas/examples/journey_browser.rs
expect true "one onboarding file among others" README.md web/package.json crates/gruntas/src/cli/doctor.rs
expect false "docs only" README.md CHANGELOG.md docs/setup.md
expect false "elsewhere in the CLI" crates/gruntas/src/cli/billing.rs
expect false "a name that only contains one" crates/gruntas/src/cli/assistant/setup.rs crates/gruntas/src/cli/myserver.rs
expect false "another workflow" .github/workflows/bench.yml
expect false "nothing" ""

# A file moved or renamed takes its pattern with it: one that matches no
# tracked file guards nothing.
files=$(git ls-files)
while IFS= read -r p; do
  grep -qE -- "$p" <<<"$files" || { echo "FAIL  no file matches $p"; failed=1; }
done < <(scripts/journey_paths.sh --patterns)
exit "$failed"
