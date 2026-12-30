#!/usr/bin/env bash
# nextest's setup script: every test process gets a scratch GRUNTAS_HOME, so
# nothing a test runs — gruntas's own git, which makes the home — creates the
# developer's real ~/.gruntas or copies krowk's ~/.krowk into it. And mains
# power (SV05), so a daemon a test starts on a laptop on battery still takes
# work: a test that clears its environment pins it again, and a battery test
# sets it to `battery`.
set -euo pipefail
home="$PWD/target/gruntas-test-home"
mkdir -p "$home"
chmod 700 "$home"
echo "GRUNTAS_HOME=$home" >> "$NEXTEST_ENV"
echo "GRUNTAS_TEST_POWER=ac" >> "$NEXTEST_ENV"
# No test asks the developer's own Tailscale: one that wants a Tailscale
# names its stand-in, and one that clears its environment pins this again.
echo "GRUNTAS_TAILSCALE_SOCKET=$home/no-tailscale.sock" >> "$NEXTEST_ENV"
# Every presence list read live, as the tests move the registry's clock and
# read at once; one test (presence.rs) holds the shared read to its window.
echo "GRUNTAS_TEST_PRESENCES_FRESH_MS=0" >> "$NEXTEST_ENV"
