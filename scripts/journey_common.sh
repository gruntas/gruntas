#!/usr/bin/env bash
# journey_common.sh — the owner's run (Onboarding A's D19, R-ONB2-10), the
# helpers that are the same on every platform: the build, the releases, the
# agent's calls, A's board. journey_linux.sh (A09) and journey_macos.sh (A10)
# source it, set their platform up, and source journey_run.sh, the run and
# its assertions; their headers say what the setup is and how to run it.
#
# In order: the platform script checks its tools, calls `journey_begin` and
# `journey_build`, sets up the machine, the sandbox, the two users, the
# registry and ssh, then sources journey_run.sh, which is the run itself.
# Before that it has defined:
#
#   PLATFORM OS SERVICE STOP_WORDS           the words and names used below
#   A_USER B_USER A_HOME B_HOME SANDBOX      who, and the command sandbox
#   sha256 resign                            files: checksums, a signature
#   as_a as_person_a agent_pty               A: a command, a person, the agent
#   a_server                                 A: its server started
#   on_b on_b_tty b_ssh agent_b              B: over ssh, off and on a
#                                            terminal, with stdin, sandboxed
#   srv_active srv_installed srv_pid         B's service, as its manager
#   srv_stop srv_diagnostics                 has it
#   freeze_announcer thaw_announcer          the announcer's thread in the
#                                            server of a pid, stopped alone
#                                            (1: it has none) and let go
#   assert_logout                            assertion 7, or nothing where a
#                                            logout cannot be had
#
# It runs under macOS's own bash (3.2) and BSD tools as well as Linux's.

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=${JOURNEY_WORK:-/tmp/gruntas-journey}
B_HOST=DESKTOP-CI0001.localdomain
V1=2099.1.1
V2=2099.1.2
PORT=8787
API=http://127.0.0.1:$PORT/v1
# The release source's clock: outside the default upgrade window (03:00–06:00,
# the machine's TZ is UTC), so only a machine just added takes V2 now; long
# after V2's publication, so it is soaked.
CLOCK_AT=2099-01-20T14:30:00Z
PUBLISHED_AT=2099-01-01T00:00:00Z
OPT=/opt/gruntas-journey
SRV=$OPT/srv

# The working directory and the results, emptied.
journey_begin() {
  START=$(date +%s)
  rm -rf "$WORK"
  mkdir -p "$WORK"
  RESULTS=$WORK/results.tsv
  : >"$RESULTS"
}

since() { echo $(($(date +%s) - $1)); }
say() { printf '[%3ss] %s\n' "$(since "$START")" "$*"; }

# check <id> <ticket> <pass|fail> <what> <why>: one assertion's outcome.
check() {
  printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >>"$RESULTS"
  say "$(echo "$3" | tr a-z A-Z) $1 $4 — $5"
}

# bounded <seconds> <command…>: killed past its time. macOS has no `timeout`.
bounded() { perl -e 'alarm shift; exec @ARGV or exit 127' "$@"; }

# ---------------------------------------------------------------------------
# The build: one debug build of gruntas (with the harness), gruntas-mcp and
# the stand-in registry. Stamped V1 below, so way A pushes V1 to B.
# ---------------------------------------------------------------------------
journey_build() {
  if [ -n "${JOURNEY_BIN:-}" ]; then
    BIN=$JOURNEY_BIN
  else
    say "building"
    (cd "$ROOT" && GRUNTAS_VERSION=$V1 cargo build --locked -p gruntas --features harness --bin gruntas --bin gruntas-mcp --example journey_browser -p gruntas-devregistry --bin devregistry)
    BIN=$ROOT/target/debug
  fi
}

# stamp <in> <out> <version>: then signed again where the platform holds a
# binary to its signature (`resign`).
stamp() {
  python3 - "$1" "$2" "$3" <<'EOF'
import sys
src, dst, version = sys.argv[1], sys.argv[2], sys.argv[3].encode()
prefix, slot = b"GRUNTAS-TEST-VERSION-STAMP:", 64
data = bytearray(open(src, "rb").read())
at = data.find(prefix)
assert at >= 0 and data.find(prefix, at + 1) < 0, "the debug build carries its version stamp once"
start = at + len(prefix)
data[start:at + slot] = version + b"\0" * (slot - len(prefix) - len(version))
open(dst, "wb").write(data)
EOF
  chmod 0755 "$2"
  resign "$2"
}

# publish <version>: the platform's archive, release.json, checksums.txt
# and a stand-in Sigstore bundle (GRUNTAS_TEST_UPGRADE_VERIFIER=accept
# takes it), and the release in releases.json.
publish() {
  local v=$1 dir=$SRV/releases/v$1 arch
  arch=$(uname -m | sed 's/x86_64/amd64/; s/aarch64/arm64/')
  local stage=$WORK/release-$v
  mkdir -p "$dir" "$stage"
  stamp "$BIN/gruntas" "$stage/gruntas" "$v"
  # Both binaries of a release are its version, as the release workflow
  # builds them: B's gruntas-mcp after the take is V2's.
  stamp "$BIN/gruntas-mcp" "$stage/gruntas-mcp" "$v"
  chmod 0755 "$stage/gruntas-mcp"
  local archive=gruntas_${v}_${OS}_${arch}.tar.gz
  COPYFILE_DISABLE=1 tar -C "$stage" -cf - gruntas gruntas-mcp | gzip -1 >"$dir/$archive"
  printf '{"version":"%s","security":false}' "$v" >"$dir/release.json"
  (cd "$dir" && sha256 "$archive" release.json >checksums.txt)
  echo "{}" >"$dir/checksums.txt.sigstore.json"
  python3 - "$SRV/releases/releases.json" "$v" "$PUBLISHED_AT" <<'EOF'
import json, sys
path, v, at = sys.argv[1:]
rs = [r for r in json.load(open(path)) if r["tag_name"] != "v" + v]
rs.append({"tag_name": "v" + v, "published_at": at, "draft": False, "prerelease": False})
json.dump(rs, open(path, "w"))
EOF
  chmod -R a+rX "$SRV/releases"
}

# The release source, empty, and V1 where A runs it from.
journey_releases() {
  # Cleared first: an earlier run's journey logs and releases must not be read
  # as this run's.
  sudo rm -rf "$SRV"
  sudo install -d -m 0755 "$SRV" "$SRV/releases"
  sudo install -d -m 1777 "$SRV/log"
  sudo chown "$(id -u)" "$SRV/releases"
  echo "[]" >"$SRV/releases/releases.json"
  echo "$CLOCK_AT" >"$SRV/releases/clock"
  stamp "$BIN/gruntas" "$WORK/gruntas" "$V1"
  sudo install -m 0755 "$WORK/gruntas" "$OPT/v1/gruntas"
  sudo install -m 0755 "$BIN/gruntas-mcp" "$OPT/v1/gruntas-mcp"
}

# agent_a <command line>: the agent on A runs it; prints its output, returns
# its exit code. Each call's id is the clock's and two random numbers, not a
# counter: a call in a command substitution runs in a subshell, which would
# not count.
# Bounded: a dead harness, or a command running past 120 s, is exit 124.
agent_a() {
  local id line
  id=$(date +%s).$RANDOM$RANDOM
  line="$id $(printf %s "$1" | base64 | tr -d '\n')"
  if ! ps -p "$HARNESS_PID" >/dev/null || ! bounded 10 bash -c 'printf "%s\n" "$1" >"$2"' _ "$line" "$AG/in"; then
    echo "journey: the agent's harness is gone" >&2
    return 124
  fi
  local until=$(($(date +%s) + 120))
  until [ -f "$AG/code.$id" ]; do
    [ "$(date +%s)" -lt "$until" ] || { echo "journey: the agent's command ran past 120 s: $1" >&2; return 124; }
    sleep 0.1
  done
  cat "$AG/out.$id"
  return "$(cat "$AG/code.$id")"
}

# B as A's board shows it: the machine that is not A, as JSON, or nothing.
b_on_board() {
  agent_a "gruntas machines --json" 2>/dev/null | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(1)
d = d.get("data", d)
for m in d.get("machines", []):
    if not m.get("thisMachine") and m.get("chainName", m.get("name")) != "owner-desktop":
        print(json.dumps(m)); sys.exit(0)
sys.exit(1)'
}
# A JSON field of B's board entry.
field() { python3 -c "import json,sys; v=json.loads(sys.argv[1]).get(sys.argv[2]); print('' if v is None else v)" "$1" "$2"; }
