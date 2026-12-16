#!/usr/bin/env bash
# The `gate` job's verdict (DC09). Reads `toJSON(needs)` on stdin; every
# dependency must have succeeded. A skipped or cancelled one fails the gate,
# so it can never pass by being left out. The one exception is named by the
# caller: jobs that are skipped by design on this event (the Linux `make
# check` runs only exist on the merge queue). Usage:
#   gate_check.sh [allowed-skipped-job ...] < needs.json
set -euo pipefail

allowed=("$@")
bad=0
# Read the verdicts first: a process substitution's exit status is ignored, so
# a jq failure (bad or empty input) would otherwise leave nothing to fail on.
rows=$(jq -r 'to_entries[] | [.key, .value.result] | @tsv') || exit 1
if [ -z "$rows" ]; then
  echo "FAIL: no dependencies in the input" >&2
  exit 1
fi
while IFS=$'\t' read -r job result; do
  if [ "$result" = success ]; then
    continue
  fi
  for a in ${allowed[@]+"${allowed[@]}"}; do
    if [ "$a" = "$job" ] && [ "$result" = skipped ]; then
      echo "ok:   $job skipped by design on this event"
      continue 2
    fi
  done
  echo "FAIL: $job is $result" >&2
  bad=1
done <<<"$rows"

if [ "$bad" -ne 0 ]; then
  exit 1
fi
echo "gate: every dependency succeeded"
