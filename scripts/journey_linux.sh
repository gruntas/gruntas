#!/usr/bin/env bash
# journey_linux.sh — the owner's run, replayed on Linux with real systemd
# (Onboarding A's D19, R-ONB2-10; ticket A09).
#
# On 2026-12-15 the owner added a machine and it took 23 minutes: the new
# machine joined, but its server never started, never announced, took a raw
# host name and stayed invisible, while every test stayed green against a
# fake service manager. This replays that run against real pieces: a real
# systemd user manager for each machine (linger on), real ssh between them,
# the stand-in registry (devregistry), a debug build so the test seams
# (journey log, release source, clock) are compiled in.
#
# The setup:
#   - A, an existing user `journey-a` (GRUNTAS_DEVICE_NAME owner-desktop),
#     already signed in and joined, its server installed. A former name
#     is staged: A is renamed studio, then laptop, so `studio` is a name
#     one of the person's machines held.
#   - B, a fresh user `ada` with a fresh home on a host named
#     DESKTOP-CI0001.localdomain, nothing installed.
#   - An agent on A: a stand-in for Claude Code with a person at it (on a
#     pseudo-terminal, registered through the plugin's own SessionStart hook,
#     so it is attended), whose every command runs in the command sandbox
#     (`sandbox` below): bubblewrap, a session of its own with no terminal,
#     stdin closed, the environment cut to an allowlist.
#   - The join is way A: the agent runs `gruntas machines add ada@localhost`.
#   - An upgrade is staged during B's setup: release 2099.1.2 is published,
#     just before the join, to the release source B's server reads, with the
#     clock outside its upgrade window, so B's first server meets it, stages
#     it, and, once A's board shows it, restarts onto it at once: a machine
#     just added takes the newest release at any hour (D16).
#
# The assertions (R-ONB2-10, on Linux), each recorded PASS or FAIL in
# $WORK/results.tsv and the job summary, the run going on past a failure so
# one run shows them all:
#   1. B is on A's board (online) within 90 s of the join;
#   2. B's server status reads serving, announced within 30 s of the join,
#      and B is on the new version (2099.1.2), serving and announced, within
#      60 s of first appearing on A's board, never reading not running there
#      meanwhile;
#   3. B's name is clean (no raw host name);
#   4. a rename of B onto the staged former name `studio` succeeds;
#   5. with B's announcer killed (its thread frozen under ptrace), `gruntas
#      doctor` fails on it; it stays unseen 30 s with no fix (the control);
#      gruntas_doctor {fix:true} then has B seen again within 30 s;
#   6. after `systemctl --user stop`, bare `gruntas` has the server back
#      within 15 s;
#   7. the server survives B's logout (linger);
#   8. the journey log records 0 pastes (no code, no link carried by hand),
#      and the widest line, of the log and of way A's screen, is ≤72.
#
# It changes the machine it runs on: it creates two users, renames the host,
# starts sshd, and deletes the two users at the end (off CI it refuses
# users that already exist). So it runs only in CI or
# with JOURNEY_I_MEAN_IT=1, in a throwaway VM with systemd, sudo, sshd,
# bubblewrap and python3:
#
#   JOURNEY_I_MEAN_IT=1 scripts/journey_linux.sh
#
# It builds what it needs (cargo, debug profile) unless JOURNEY_BIN names a
# directory holding gruntas, gruntas-mcp and devregistry already built with
# GRUNTAS_VERSION=2099.1.1. Everything it writes is under $JOURNEY_WORK
# (default /tmp/gruntas-journey). Exits 0 only when every assertion passed.

set -euo pipefail
trap '[[ $- == *e* ]] && echo "journey_linux.sh: line $LINENO failed: $BASH_COMMAND" >&2' ERR

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=${JOURNEY_WORK:-/tmp/gruntas-journey}
A_USER=journey-a
B_USER=ada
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
SRV=/srv/gruntas-journey

if [ "${CI:-}" != true ] && [ "${JOURNEY_I_MEAN_IT:-}" != 1 ]; then
  echo "journey_linux.sh creates users, renames this host and starts sshd: run it in CI or a throwaway VM, with JOURNEY_I_MEAN_IT=1" >&2
  exit 2
fi
for tool in sudo systemctl loginctl script python3 ssh-keygen; do
  command -v "$tool" >/dev/null || { echo "journey_linux.sh needs $tool" >&2; exit 2; }
done
sudo -n true || { echo "journey_linux.sh needs password-free sudo" >&2; exit 2; }

START=$(date +%s)
since() { echo $(($(date +%s) - $1)); }
say() { printf '[%3ss] %s\n' "$(since "$START")" "$*"; }

rm -rf "$WORK"
mkdir -p "$WORK"
RESULTS=$WORK/results.tsv
: >"$RESULTS"

# check <id> <ticket> <pass|fail> <what> <why>: one assertion's outcome.
check() {
  printf '%s\t%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" "$5" >>"$RESULTS"
  say "$(echo "$3" | tr a-z A-Z) $1 $4 — $5"
}

# ---------------------------------------------------------------------------
# The build: one debug build of gruntas (with the harness), gruntas-mcp and
# the stand-in registry. Stamped V1 below, so way A pushes V1 to B.
# ---------------------------------------------------------------------------
if [ -n "${JOURNEY_BIN:-}" ]; then
  BIN=$JOURNEY_BIN
else
  say "building"
  (cd "$ROOT" && GRUNTAS_VERSION=$V1 cargo build --locked -p gruntas --features harness --bin gruntas --bin gruntas-mcp -p gruntas-devregistry --bin devregistry)
  BIN=$ROOT/target/debug
fi

# ---------------------------------------------------------------------------
# The machine: host name, user namespaces for bubblewrap, sshd.
# ---------------------------------------------------------------------------
# Off CI the users must be new: the run overwrites their ssh keys and
# deletes them, homes and all, at the end.
if [ "${CI:-}" != true ]; then
  for u in "$A_USER" "$B_USER"; do
    if id "$u" >/dev/null 2>&1; then
      echo "journey_linux.sh: user $u already exists here; it would be overwritten and deleted — run it where it doesn't" >&2
      exit 2
    fi
  done
fi
OLD_HOST=$(hostname)
cleanup() {
  set +e
  [ -n "${HARNESS_PID:-}" ] && sudo kill "$HARNESS_PID" 2>/dev/null
  [ -n "${REGISTRY_PID:-}" ] && kill "$REGISTRY_PID" 2>/dev/null
  [ -n "${CLOCK_PID:-}" ] && kill "$CLOCK_PID" 2>/dev/null
  [ -n "${TAKE_PID:-}" ] && kill "$TAKE_PID" 2>/dev/null
  [ -f "$WORK/etc-environment" ] && sudo cp "$WORK/etc-environment" /etc/environment
  [ -n "${FREEZER_PID:-}" ] && sudo kill "$FREEZER_PID" 2>/dev/null
  sudo rm -f /etc/ssh/sshd_config.d/50-gruntas-journey.conf
  [ -f "$WORK/etc-hosts" ] && sudo cp "$WORK/etc-hosts" /etc/hosts
  if [ "${CI:-}" != true ]; then
    sudo systemctl restart "${SSHD:-ssh}" 2>/dev/null
    for u in "$B_USER" "$A_USER"; do
      sudo loginctl disable-linger "$u" 2>/dev/null
      sudo loginctl terminate-user "$u" 2>/dev/null
      sudo userdel -r "$u" 2>/dev/null
    done
    sudo hostnamectl set-hostname "$OLD_HOST"
    sudo rm -rf "$SRV"
  fi
}
trap cleanup EXIT

say "setting up the machine"
# A stock /etc/environment, as a person's Ubuntu has: a hosted runner's
# names the runner's own runtime and config directories (XDG_RUNTIME_DIR,
# XDG_CONFIG_HOME), which pam_env would hand every user's login and user
# manager. Put back at the end.
sudo cp /etc/environment "$WORK/etc-environment"
echo 'PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/games:/usr/local/games:/snap/bin"' | sudo tee /etc/environment >/dev/null
sudo cp /etc/hosts "$WORK/etc-hosts"
grep -q "$B_HOST" /etc/hosts || echo "127.0.1.1 $B_HOST" | sudo tee -a /etc/hosts >/dev/null
sudo hostnamectl set-hostname "$B_HOST"
sudo sysctl -qw kernel.apparmor_restrict_unprivileged_userns=0 2>/dev/null || true
# sshd, and the user bus a desktop's user manager has (dbus-user-session).
missing=()
[ -x /usr/sbin/sshd ] || missing+=(openssh-server)
[ -e /usr/lib/systemd/user/dbus.socket ] || missing+=(dbus-user-session)
command -v bwrap >/dev/null || missing+=(bubblewrap)
if [ ${#missing[@]} -gt 0 ]; then
  sudo apt-get install -y -qq "${missing[@]}" >/dev/null
fi
# The stand-in registry's address and the release seams reach B's ssh
# sessions this way; nothing else is let through (see `sandbox`).
echo "PermitUserEnvironment yes" | sudo tee /etc/ssh/sshd_config.d/50-gruntas-journey.conf >/dev/null
sudo ssh-keygen -A
if systemctl list-unit-files ssh.service >/dev/null 2>&1; then SSHD=ssh; else SSHD=sshd; fi
sudo systemctl enable -q "$SSHD"
sudo systemctl restart "$SSHD"

# The command sandbox, shared by both users: an agent's command as gruntas
# runs one (gruntas_harness::sandbox) — bubblewrap, a new session so no
# controlling terminal, stdin closed, the environment cleared to the
# sandbox's allowlist (PATH, LANG, USER, LOGNAME, HOME, LC_*) plus what the
# user's own session has that gruntas needs to find its server and the
# stand-in: the runtime directory, TZ, the registry and the test seams, and
# the harness's marker.
sudo install -d -m 0755 "$OPT/v1" "$OPT/libexec"
sudo tee "$OPT/libexec/sandbox" >/dev/null <<'EOF'
#!/bin/bash
keep=(PATH LANG USER LOGNAME HOME XDG_RUNTIME_DIR TZ GRUNTAS_API_URL GRUNTAS_TEST_JOURNEY_LOG GRUNTAS_TEST_UPGRADE_RELEASES GRUNTAS_TEST_UPGRADE_VERIFIER GRUNTAS_TEST_UPGRADE_CLOCK CLAUDECODE)
args=()
for k in "${keep[@]}"; do
  [ -n "${!k:-}" ] && args+=(--setenv "$k" "${!k}")
done
while IFS='=' read -r k v; do
  case "$k" in LC_*) args+=(--setenv "$k" "$v") ;; esac
done < <(env)
exec bwrap --dev-bind / / --new-session --die-with-parent --clearenv "${args[@]}" -- "$@" </dev/null
EOF
sudo chmod 0755 "$OPT/libexec/sandbox"
SANDBOX=$OPT/libexec/sandbox

# ---------------------------------------------------------------------------
# The release source: V1 (what A runs, and pushes) and V2 (staged later),
# each a copy of the build with its version stamped into its bytes, as the
# auto-upgrade fixtures make them (crates/gruntas/tests/auto_upgrade/fixture.rs).
# ---------------------------------------------------------------------------
# Cleared first: an earlier run's journey logs and releases must not be read
# as this run's.
sudo rm -rf "$SRV"
sudo install -d -m 0755 "$SRV" "$SRV/releases"
sudo install -d -m 1777 "$SRV/log"
sudo chown "$(id -u)" "$SRV/releases"
echo "[]" >"$SRV/releases/releases.json"
echo "$CLOCK_AT" >"$SRV/releases/clock"

# stamp <in> <out> <version>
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
  chmod 0755 "$stage/gruntas" "$stage/gruntas-mcp"
  local archive=gruntas_${v}_linux_${arch}.tar.gz
  tar -C "$stage" -cf - gruntas gruntas-mcp | gzip -1 >"$dir/$archive"
  printf '{"version":"%s","security":false}' "$v" >"$dir/release.json"
  (cd "$dir" && sha256sum "$archive" release.json >checksums.txt)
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

stamp "$BIN/gruntas" "$WORK/gruntas" "$V1"
sudo install -m 0755 "$WORK/gruntas" "$OPT/v1/gruntas"
sudo install -m 0755 "$BIN/gruntas-mcp" "$OPT/v1/gruntas-mcp"

# ---------------------------------------------------------------------------
# The two users, each with a systemd user manager kept by linger, and the
# stand-in registry.
# ---------------------------------------------------------------------------
"$BIN/devregistry" -addr "127.0.0.1:$PORT" >"$WORK/registry.log" 2>&1 &
REGISTRY_PID=$!

for u in "$A_USER" "$B_USER"; do
  id "$u" >/dev/null 2>&1 || sudo useradd -m -s /bin/bash "$u"
done
A_UID=$(id -u "$A_USER")
B_UID=$(id -u "$B_USER")
A_HOME=$(getent passwd "$A_USER" | cut -d: -f6)
B_HOME=$(getent passwd "$B_USER" | cut -d: -f6)

# What each user's sessions and user manager have beyond a stock login: the
# registry's address (the stand-in's, where a release has its own), TZ,
# and on B the release seams and the journey log.
A_ENV="GRUNTAS_API_URL=$API
TZ=UTC
GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/journey-a.log"
B_ENV="GRUNTAS_API_URL=$API
TZ=UTC
GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/journey-b.log
GRUNTAS_TEST_UPGRADE_RELEASES=$SRV/releases
GRUNTAS_TEST_UPGRADE_VERIFIER=accept
GRUNTAS_TEST_UPGRADE_CLOCK=$SRV/releases/clock"
for side in A B; do
  if [ $side = A ]; then u=$A_USER h=$A_HOME envs=$A_ENV; else u=$B_USER h=$B_HOME envs=$B_ENV; fi
  sudo -u "$u" mkdir -p "$h/.config/environment.d" "$h/.ssh"
  sudo -u "$u" chmod 700 "$h/.ssh"
  printf '%s\n' "$envs" | sudo -u "$u" tee "$h/.config/environment.d/50-gruntas-journey.conf" "$h/.ssh/environment" >/dev/null
  sudo loginctl enable-linger "$u"
done
for uid in "$A_UID" "$B_UID"; do
  for _ in $(seq 200); do sudo test -S "/run/user/$uid/systemd/private" && break; sleep 0.1; done
  sudo test -S "/run/user/$uid/systemd/private" || { sudo ls -la "/run/user/$uid" >&2; echo "no user manager for uid $uid" >&2; exit 1; }
done

# A reaches B over ssh with its own key, B's host key already known (way A
# holds anything but a person to strict host keys).
sudo -u "$A_USER" ssh-keygen -q -t ed25519 -N '' -f "$A_HOME/.ssh/id_ed25519"
sudo -u "$A_USER" chmod 600 "$A_HOME/.ssh/id_ed25519"
sudo cat "$A_HOME/.ssh/id_ed25519.pub" | sudo -u "$B_USER" tee "$B_HOME/.ssh/authorized_keys" >/dev/null
sudo -u "$B_USER" chmod 600 "$B_HOME/.ssh/authorized_keys"
for _ in $(seq 100); do ssh-keyscan -t ed25519 localhost >"$WORK/known_hosts" 2>"$WORK/keyscan.err" && [ -s "$WORK/known_hosts" ] && break; sleep 0.2; done
[ -s "$WORK/known_hosts" ] || { cat "$WORK/keyscan.err"; systemctl status --no-pager "$SSHD"; echo "sshd does not answer" >&2; exit 1; }
sudo -u "$A_USER" tee "$A_HOME/.ssh/known_hosts" <"$WORK/known_hosts" >/dev/null
say "A is $A_USER (uid $A_UID), B is $B_USER (uid $B_UID); this script runs as uid $(id -u)"
# The person's own ssh from A to B works, unattended and strict, before
# gruntas is asked to use it.
if ! sudo -u "$A_USER" -H ssh -T -o BatchMode=yes -o StrictHostKeyChecking=yes "$B_USER@localhost" true </dev/null 2>"$WORK/ssh-check.txt"; then
  cat "$WORK/ssh-check.txt" "$WORK/known_hosts" >&2
  echo "A cannot reach B over ssh" >&2
  exit 1
fi

for _ in $(seq 100); do curl -fs "http://127.0.0.1:$PORT/" -o /dev/null && break; sleep 0.1; done

# as_a <command…>: a command as A in A's own login environment, no terminal.
as_a() {
  sudo -u "$A_USER" -H env -i HOME="$A_HOME" USER="$A_USER" LOGNAME="$A_USER" PATH="$OPT/v1:/usr/local/bin:/usr/bin:/bin" \
    XDG_RUNTIME_DIR="/run/user/$A_UID" LANG=C.UTF-8 $A_ENV "$@" </dev/null
}
# as_person_a <command line>: as A at a terminal: a person.
as_person_a() {
  as_a TERM=dumb script -qec "$1" /dev/null
}
# on_b <command line>: over ssh, as B, no terminal, B's ssh environment.
on_b() {
  sudo -u "$A_USER" -H ssh -T -o BatchMode=yes "$B_USER@localhost" "$@" </dev/null
}
# agent_b <args…>: gruntas on B, from an agent's shell there: sandboxed.
agent_b() {
  on_b "CLAUDECODE=1 timeout 60 $SANDBOX \$HOME/.local/bin/gruntas $*"
}
b_systemctl() {
  sudo -u "$B_USER" env XDG_RUNTIME_DIR="/run/user/$B_UID" systemctl --user "$@"
}
on_b 'id; env | sort' >"$WORK/b-ssh-env.txt" 2>&1 || true
on_b "$SANDBOX env" >"$WORK/b-sandbox-env.txt" 2>&1 || true

# ---------------------------------------------------------------------------
# A, already joined: signed in off a terminal (the sign-in approved at the
# stand-in, as a person's browser would), its server installed, and renamed
# twice so `studio` is a former name of one of the person's machines.
# ---------------------------------------------------------------------------
say "A: signing in"
# A's own setup is before the journey: its sign-in link is not one the
# journey puts the person through, so its events go to a log of their own.
A_BEFORE="GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/before-a.log"
as_a "$A_BEFORE" GRUNTAS_DEVICE_NAME=owner-desktop GRUNTAS_TEST_SETUP_WAIT_SECS=2 gruntas setup --no-plugins --format human >"$WORK/a-setup-1.txt" 2>&1 || true
code=$(grep -o 'authorizations/new?code=[A-Z0-9-]*' "$WORK/a-setup-1.txt" | head -1 | cut -d= -f2)
[ -n "$code" ] || { cat "$WORK/a-setup-1.txt"; echo "A's setup showed no sign-in" >&2; exit 1; }
curl -fs -X POST "http://127.0.0.1:$PORT/_approve/cli/authorizations/$code/approval" -o /dev/null
as_a "$A_BEFORE" GRUNTAS_DEVICE_NAME=owner-desktop GRUNTAS_TEST_SETUP_WAIT_SECS=2 gruntas setup --no-plugins --format human >"$WORK/a-setup-2.txt" 2>&1 \
  || { cat "$WORK/a-setup-2.txt"; echo "A's setup did not finish" >&2; exit 1; }
as_a "$A_BEFORE" gruntas server install --format human >"$WORK/a-server.txt" 2>&1 || true
for _ in $(seq 150); do
  as_a gruntas server status --json 2>/dev/null | python3 -c 'import json,sys; sys.exit(0 if json.load(sys.stdin)["data"]["running"] else 1)' && break
  sleep 0.2
done
as_person_a "$A_BEFORE gruntas machines rename owner-desktop studio" >"$WORK/a-rename.txt" 2>&1
as_person_a "$A_BEFORE gruntas machines rename studio laptop" >>"$WORK/a-rename.txt" 2>&1
say "A: joined as laptop, formerly studio"

# ---------------------------------------------------------------------------
# The agent on A: a stand-in for Claude Code with a person at it. It runs
# on a pseudo-terminal (`script`), under the name `claude`, registers its
# session through the plugin's SessionStart hook (so gruntas reads it as
# attended), then runs each command it is handed in the sandbox: no
# terminal, stdin closed. Commands come through a FIFO; each one's output
# and exit code land beside it.
# ---------------------------------------------------------------------------
AG=$WORK/agent
mkdir -p "$AG"
chmod 1777 "$AG"
mkfifo -m 0666 "$AG/in"
sudo install -m 0755 /dev/stdin "$OPT/libexec/claude" <<EOF
#!/bin/bash
cd "$AG"
printf '{"session_id":"journey-a","cwd":"%s","hook_event_name":"SessionStart","source":"startup"}' "$AG" | gruntas hook claude SessionStart >"$AG/hook.out" 2>&1
echo \$? >"$AG/ready"
while :; do
  read -r id cmd <"$AG/in" || continue
  [ "\$id" = quit ] && exit 0
  CLAUDECODE=1 $SANDBOX bash -c "\$(printf %s "\$cmd" | base64 -d)" >"$AG/out.\$id" 2>&1
  echo \$? >"$AG/code.\$id.tmp" && mv "$AG/code.\$id.tmp" "$AG/code.\$id"
done
EOF
as_a TERM=dumb script -qefc "$OPT/libexec/claude" /dev/null >"$WORK/harness.log" 2>&1 &
HARNESS_PID=$!
for _ in $(seq 100); do [ -f "$AG/ready" ] && break; sleep 0.1; done
[ "$(cat "$AG/ready" 2>/dev/null)" = 0 ] || { cat "$AG/hook.out" "$WORK/harness.log"; echo "the agent's session did not register" >&2; exit 1; }

# agent_a <command line>: the agent on A runs it; prints its output, returns
# its exit code. Each call's id is the clock's, not a counter: a call in a
# command substitution runs in a subshell, which would not count.
# Bounded: a dead harness, or a command running past 120 s, is exit 124.
agent_a() {
  local id line
  id=$(date +%s%N)
  line="$id $(printf %s "$1" | base64 -w0)"
  if [ ! -d "/proc/$HARNESS_PID" ] || ! timeout 10 bash -c 'printf "%s\n" "$1" >"$2"' _ "$line" "$AG/in"; then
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

# ---------------------------------------------------------------------------
# The join, way A, with an upgrade out for it to meet.
# ---------------------------------------------------------------------------
# The release is out before the join, so B's setup is what meets it: its
# server's first check finds it, stages it and restarts onto it.
publish "$V2"
# The release seam's clock (FileClock) reads a file, so a written time
# stands still: a first start's 5-minute trial would never end and a
# staged release never be restarted onto. From the join on it runs at real
# speed from 14:30, outside the window. Not faster: the trial's own limits
# (a new version opens its socket within 30 s) read the same clock.
python3 - "$SRV/releases/clock" "$CLOCK_AT" <<'EOF2' &
import datetime, os, sys, time
path, at = sys.argv[1], datetime.datetime.fromisoformat(sys.argv[2].replace("Z", "+00:00"))
t0 = time.monotonic()
while True:
    now = at + datetime.timedelta(seconds=time.monotonic() - t0)
    with open(path + ".tmp", "w") as f:
        f.write(now.strftime("%Y-%m-%dT%H:%M:%SZ") + "\n")
    os.chmod(path + ".tmp", 0o644)
    os.replace(path + ".tmp", path)
    time.sleep(0.5)
EOF2
CLOCK_PID=$!
# The take, watched from before the join (B may restart onto V2 while
# the join still runs): once a second, as A's board shows B and as B's own
# `server status` reads, one line of $WORK/take.tsv each: the time, B on
# the board (online, version) and B's server (serving and announced: it
# runs, is reachable, and has no not_announced blocker; its version).
# Outside the agent and the journey log: it measures, it is not the
# person's journey.
take_watch() {
  while [ ! -f "$WORK/take.stop" ]; do
    local at board status
    at=$(date +%s)
    # Each call bounded (perl's alarm: macOS has no timeout), so one slow
    # second is a row of unknowns, not a watch that stops.
    board=$(as_a env -u GRUNTAS_TEST_JOURNEY_LOG perl -e 'alarm shift; exec @ARGV' 5 gruntas machines --json 2>/dev/null || true)
    status=$(on_b "env -u GRUNTAS_TEST_JOURNEY_LOG perl -e 'alarm shift; exec @ARGV' 5 \$HOME/.local/bin/gruntas server status --json" 2>/dev/null || true)
    python3 - "$at" "$board" "$status" >>"$WORK/take.tsv" <<'EOF2' || true
import json, sys
at, board, status = sys.argv[1:4]
# "?": A's board could not be read this second, which says nothing of B.
online, version = "?", ""
try:
    d = json.loads(board)
    online = ""
    d = d.get("data", d)
    for m in d.get("machines", []):
        if not m.get("thisMachine") and m.get("chainName", m.get("name")) != "owner-desktop":
            online, version = str(bool(m.get("online"))), m.get("version") or ""
except Exception:
    pass
served = sversion = ""
try:
    s = json.loads(status)["data"]
    served = str(bool(s.get("running")) and bool(s.get("reachable")) and not any(b.get("code") == "not_announced" for b in s.get("blockers", [])))
    sversion = (s.get("daemon") or {}).get("version") or ""
except Exception:
    pass
print("\t".join([at, online, version, served, sversion]))
EOF2
    sleep 1
  done
}
: >"$WORK/take.tsv"
take_watch &
TAKE_PID=$!
say "$V2 published; the join: gruntas machines add $B_USER@localhost"
JOIN_START=$(date +%s)
set +e
agent_a "gruntas machines add $B_USER@localhost --format human" >"$WORK/way-a.txt" 2>&1
JOIN_CODE=$?
set -e
JOIN_END=$(date +%s)
say "machines add exited $JOIN_CODE after $(since "$JOIN_START")s"
sed 's/^/    | /' "$WORK/way-a.txt"
JOIN_TOOK=$(since "$JOIN_START")

# 1. B is on A's board within 90 s of the join's start, the join included.
entry=""
while [ "$(since "$JOIN_START")" -lt 90 ]; do
  entry=$(b_on_board) && [ "$(field "$entry" online)" = True ] && break
  entry=""
  sleep 2
done
if [ -n "$entry" ]; then
  check board A02 pass "B is on A's board within 90 s" "online $(since "$JOIN_START") s after the join began (the join took $JOIN_TOOK s)"
else
  last=$(agent_a "gruntas machines --json" 2>/dev/null | python3 -c 'import json,sys; print(", ".join("%s (%s)" % (m.get("handle") or m.get("name"), "online" if m.get("online") else "offline") for m in json.load(sys.stdin).get("machines", [])))' 2>/dev/null || true)
  check board A02 fail "B is on A's board within 90 s" "not online 90 s after the join began (machines add exit $JOIN_CODE after $JOIN_TOOK s); A's board lists: ${last:-nothing}"
fi

# 2. B's server status reads serving, announced within 30 s of the join;
# and B is on V2, serving and announced, within 60 s of first appearing on
# A's board, never reading not running there meanwhile (D16: a machine just
# added takes the newest release at once, and an upgrade never leaves it
# unseen). Read from the take's watch, which ran through the join.
# take_read: the watch's verdict so far, as `<ok> <why>`.
take_read() {
  python3 - "$WORK/take.tsv" "$JOIN_END" "$V2" <<'EOF2'
import sys, time
path, join_end, v2 = sys.argv[1], int(sys.argv[2]), sys.argv[3]
rows = [l.rstrip("\n").split("\t") for l in open(path) if l.count("\t") == 4]
served = [int(r[0]) for r in rows if r[3] == "True"]
board = [int(r[0]) for r in rows if r[1] == "True"]
taken = [int(r[0]) for r in rows if r[1] == "True" and r[2] == v2 and r[3] == "True" and r[4] == v2]
if not board:
    print("wait not yet on A's board"); sys.exit()
first = board[0]
end = taken[0] if taken else None
unseen = [int(r[0]) - first for r in rows if int(r[0]) > first and (end is None or int(r[0]) < end) and r[1] not in ("True", "?")]
why = []
if not served or served[0] - join_end > 30:
    why.append("serving, announced %s" % ("%d s after the join" % (served[0] - join_end) if served else "never"))
if end is None:
    why.append("not on %s, serving and announced, yet" % v2)
elif end - first > 60:
    why.append("on %s %d s after it was on A's board" % (v2, end - first))
if unseen:
    why.append("not running on A's board %d s after it was first there" % unseen[0])
if not why:
    print("pass serving, announced %d s after the join; on %s %d s after it was on A's board, seen there throughout" % (max(0, served[0] - join_end), v2, end - first))
elif end is None and not unseen and int(rows[-1][0]) - first <= 60 and time.time() - int(rows[-1][0]) <= 15:
    print("wait " + "; ".join(why))
else:
    if time.time() - int(rows[-1][0]) > 15:
        why.append("the watch stopped %d s after the join" % (int(rows[-1][0]) - join_end))
    print("fail " + "; ".join(why))
EOF2
}
verdict="wait"
until [ "${verdict%% *}" != wait ] || [ "$(since "$JOIN_START")" -ge 180 ]; do
  sleep 1
  verdict=$(take_read)
done
touch "$WORK/take.stop"
wait "$TAKE_PID" 2>/dev/null || true
TAKE_PID=""
entry=$(b_on_board || true)
status=$(agent_b server status --json 2>/dev/null || true)
printf '%s\n' "$status" >"$WORK/b-status-after-join.json"
what="B serves, announced, within 30 s of the join, and on $V2 within 60 s of being on A's board, seen throughout"
if [ "${verdict%% *}" = pass ]; then
  check serving A07 pass "$what" "${verdict#* }"
else
  au=$(printf %s "$status" | python3 -c 'import json,sys
try: a=json.load(sys.stdin)["data"].get("autoUpgrade",{}); print(a.get("state",""), a.get("reason",""))
except Exception: print("no status")' 2>/dev/null)
  check serving A07 fail "$what" "${verdict#* }; autoUpgrade: $au (each second in take.tsv)"
fi

# 3. A clean name: what A's board and way A's screen call B.
shown=""
[ -n "$entry" ] && shown=$(field "$entry" handle) && [ -z "$shown" ] && shown=$(field "$entry" name)
[ -z "$shown" ] && shown=$(agent_a "gruntas devices --json" 2>/dev/null | python3 -c '
import json, sys
for d in json.load(sys.stdin)["data"]["devices"]:
    if d["kind"] == "device" and not d.get("this_device"):
        print(d["name"]); break' 2>/dev/null || true)
raw=$(grep -ci -e desktop-ci0001 -e localdomain "$WORK/way-a.txt" || true)
if [ -n "$shown" ] && [[ "$shown" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [[ ! "$shown" =~ desktop|ci0001|localdomain ]] && [ "$raw" = 0 ]; then
  check name A06 pass "B's name is clean" "$shown"
else
  check name A06 fail "B's name is clean" "B is called '${shown:-nothing}'; way A's screen names the raw host name on $raw line(s)"
fi

# 4. A rename onto the staged former name succeeds.
B_NAME=${shown:-$B_HOST}
set +e
said=$(agent_a "gruntas machines rename '$B_NAME' studio" 2>&1)
rc=$?
set -e
printf '%s\n' "$said" >"$WORK/b-rename.txt"
now=$(b_on_board || true)
[ -z "$now" ] && now=$(agent_a "gruntas machines --json" 2>/dev/null | python3 -c '
import json, sys
for m in json.load(sys.stdin).get("machines", []):
    if not m.get("thisMachine"):
        print(json.dumps(m)); break' 2>/dev/null || true)
if [ $rc = 0 ] && [ -n "$now" ] && [ "$(field "$now" handle)" = studio ]; then
  check rename A06 pass "a rename onto the former name studio succeeds" "B is now called studio"
  B_NAME=studio
else
  check rename A06 fail "a rename onto the former name studio succeeds" "exit $rc, B is now called '$( [ -n "$now" ] && field "$now" handle)': $(echo "$said" | tr '\n' ' ' | tr -s ' ' | cut -c1-240)"
fi

# The owner, finding no server on B, started one by hand. So does the
# journey, once 1 and 2 have failed for it, so 5–7 test what they name and
# not again the missing server. Said in the summary when it happens.
by_hand() {
  b_systemctl is-active --quiet gruntas-host.service && return
  say "B has no server running: started by hand, as the owner did"
  on_b 'script -qec "$HOME/.local/bin/gruntas server install" /dev/null' >>"$WORK/b-by-hand.txt" 2>&1 || true
  for _ in $(seq 60); do b_systemctl is-active --quiet gruntas-host.service && break; sleep 0.5; done
  BY_HAND=" (B's server started by hand where the product left none)"
}
by_hand

# 5. The announcer killed: its thread (gruntas-presence) in B's server
# frozen under ptrace, and nothing else. The server answers, the announcer
# announces nothing and records no refusal (a network cut would, and doctor
# --fix rightly leaves those alone: no restart changes them; a stopped
# process is a hung server, not a silent announcer). A thread that hangs
# still counts as running, so nothing re-arms it: only a restart cures it,
# and B coming back is the fix's doing. Doctor must fail on it; then a
# control: B stays off A's board for 30 s more with no fix; then
# gruntas_doctor {fix:true}, and B must be back, seen after the call, within
# 30 s. The stop is lifted afterwards whatever happened.
# B's lastSeen on A's board, as epoch seconds, or nothing.
last_seen() { python3 -c '
import datetime, json, sys
v = json.loads(sys.argv[1]).get("lastSeen")
print(int(datetime.datetime.fromisoformat(v.rstrip("Z").split(".")[0] + "+00:00").timestamp()) if v else "")' "$1" 2>/dev/null || true; }
b_offline() { local e; e=$(b_on_board || true); [ -z "$e" ] || [ "$(field "$e" online)" != True ]; }
pid=$(b_systemctl show -p MainPID --value gruntas-host.service 2>/dev/null || echo 0)
tid=""
if [ "${pid:-0}" != 0 ]; then
  tid=$(sudo grep -l -x 'gruntas-presenc' /proc/"$pid"/task/*/comm 2>/dev/null | head -1 | cut -d/ -f5 || true)
fi
if [ -n "$tid" ]; then
  # The freezer: holds the thread in a ptrace stop until it is killed (the
  # thread then runs on) or the process ends.
  # shellcheck disable=SC2024 # its log is this script's, not root's
  sudo python3 - "$tid" "$WORK/frozen" >"$WORK/freezer.log" 2>&1 <<'EOF3' &
import ctypes, os, signal, sys, time
libc = ctypes.CDLL(None, use_errno=True)
libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
tid = int(sys.argv[1])
if libc.ptrace(0x4206, tid, None, None) != 0 or libc.ptrace(0x4207, tid, None, None) != 0:  # SEIZE, INTERRUPT
    sys.exit("ptrace: errno %d" % ctypes.get_errno())
os.waitpid(tid, 0x40000000)  # __WALL: the interrupt's stop
open(sys.argv[2], "w").write("frozen\n")
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
while os.path.exists("/proc/%d" % tid):
    try:
        os.waitpid(tid, 0x40000000 | os.WNOHANG)
    except ChildProcessError:
        break
    time.sleep(0.2)
EOF3
  FREEZER_PID=$!
  for _ in $(seq 50); do [ -f "$WORK/frozen" ] && break; sleep 0.1; done
  [ -f "$WORK/frozen" ] || { cat "$WORK/freezer.log" >&2; echo "the announcer could not be frozen" >&2; exit 1; }
  from=$(date +%s)
  failed=""
  while [ "$(since "$from")" -lt 60 ]; do
    set +e
    said=$(agent_b doctor --json 2>&1)
    rc=$?
    set -e
    if [ $rc != 0 ] && grep -q -e not_announced -e 'Not visible' <<<"$said"; then failed=1; break; fi
    sleep 3
  done
  printf '%s\n' "$said" >"$WORK/b-doctor-killed.json"
  if [ -n "$failed" ]; then
    check doctor_fails A03 pass "doctor fails with the announcer killed" "after $(since "$from") s"
  else
    check doctor_fails A03 fail "doctor fails with the announcer killed" "60 s in, doctor exit $rc and no not_announced: $(printf %s "$said" | tr '\n' ' ' | cut -c1-200)"
  fi
  # The control: no fix, and B stays off A's board for 30 s.
  healed=""
  control=$(date +%s)
  while [ "$(since "$control")" -lt 30 ]; do
    b_offline || { healed=1; break; }
    sleep 5
  done
  b_offline || healed=1
  called=$(date +%s)
  reply=$(printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"journey","version":"1"}}}' \
    '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"gruntas_doctor","arguments":{"fix":true}}}' |
    sudo -u "$A_USER" -H ssh -T -o BatchMode=yes "$B_USER@localhost" 'timeout 60 $HOME/.local/bin/gruntas-mcp' 2>&1 | grep '"id":2' || true)
  printf '%s\n' "$reply" >"$WORK/b-gruntas-doctor.json"
  tool_ok=$(printf %s "$reply" | python3 -c 'import json,sys
try: r=json.loads(sys.stdin.read()); print("yes" if "result" in r and not r["result"].get("isError") else "no")
except Exception: print("no")')
  back=""
  seen=""
  while [ "$(since "$called")" -lt 30 ]; do
    entry=$(b_on_board || true)
    if [ -n "$entry" ] && [ "$(field "$entry" online)" = True ]; then
      seen=$(last_seen "$entry")
      if [ -n "$seen" ] && [ "$seen" -ge "$called" ]; then back=1; break; fi
    fi
    sleep 2
  done
  took=$(since "$called")
  sudo kill "$FREEZER_PID" 2>/dev/null || true
  FREEZER_PID=""
  if [ -n "$healed" ]; then
    check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "harness: the control failed, B came back on A's board with no fix, so a pass would prove nothing"
  elif [ "$tool_ok" = yes ] && [ -n "$back" ]; then
    check doctor_fix A05 pass "gruntas_doctor {fix:true} has B announced within 30 s" "offline 30 s with no fix; seen $((seen - called)) s after the call, back after $took s"
  else
    check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "tool: $(printf %s "$reply" | cut -c1-160); B seen since the call: ${back:-no} (lastSeen ${seen:-none}, called $called)"
  fi
  by_hand
else
  check doctor_fails A03 fail "doctor fails with the announcer killed" "B's server (MainPID ${pid:-none}) has no announcer thread to kill"
  check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "B's server has no announcer thread"
fi

# 6. systemctl --user stop, then bare gruntas has it back within 15 s.
if b_systemctl cat gruntas-host.service >/dev/null 2>&1; then
  b_systemctl stop gruntas-host.service || true
  from=$(date +%s)
  # Bare: no flag at all. `--format human` is the short greeting, which
  # returns before any command's restart-on-use.
  agent_b "" >"$WORK/b-bare.txt" 2>&1 || true
  back=""
  while [ "$(since "$from")" -lt 15 ]; do
    # systemd's word only: a gruntas command here could restart it itself.
    if b_systemctl is-active --quiet gruntas-host.service; then
      back=1
      break
    fi
    sleep 1
  done
  if [ -n "$back" ]; then
    check restore A02 pass "after systemctl --user stop, bare gruntas restores it within 15 s" "after $(since "$from") s"
  else
    check restore A02 fail "after systemctl --user stop, bare gruntas restores it within 15 s" "still stopped 15 s after bare gruntas; it said: $(head -3 "$WORK/b-bare.txt" | tr '\n' ' ' | cut -c1-200)"
  fi
else
  check restore A02 fail "after systemctl --user stop, bare gruntas restores it within 15 s" "B has no gruntas-host.service: the join installed no server"
fi

# 7. It survives a logout, linger on: B's sessions, one held open for it,
# all ended.
by_hand
sudo -u "$A_USER" -H ssh -T -o BatchMode=yes "$B_USER@localhost" 'sleep 300' </dev/null >/dev/null 2>&1 &
HELD=$!
sleep 2
before=$(b_systemctl show -p MainPID --value gruntas-host.service 2>/dev/null || echo 0)
ended=0
for s in $(loginctl show-user "$B_USER" -p Sessions --value 2>/dev/null); do
  sudo loginctl terminate-session "$s" && ended=$((ended + 1))
done
kill "$HELD" 2>/dev/null || true
sleep 3
left=$(loginctl show-user "$B_USER" -p Sessions --value 2>/dev/null || true)
after=$(b_systemctl show -p MainPID --value gruntas-host.service 2>/dev/null || echo 0)
if [ "$ended" = 0 ] || [ -n "$left" ]; then
  check logout A02 fail "the server survives a logout" "no logout happened: $ended session(s) ended, still open: ${left:-none}"
elif [ "${before:-0}" != 0 ] && [ "$before" = "$after" ] && b_systemctl is-active --quiet gruntas-host.service; then
  check logout A02 pass "the server survives a logout" "$ended session(s) ended; pid $after still serving"
else
  check logout A02 fail "the server survives a logout" "server pid before the logout ${before:-none}, after ${after:-none}"
fi

# 8. The journey log: 0 pastes, widest line ≤72. Each user's log is 0600,
# so read as root. 0 must mean something: B's log must hold its setup's
# service-manager commands, and A's agent's commands must carry the log's
# variable (way A records nothing on A, so A's log may well not exist).
logs_ok=""
if sudo test -s "$SRV/log/journey-b.log" && sudo grep -q -P '^command\t' "$SRV/log/journey-b.log" &&
  [ "$(agent_a 'printenv GRUNTAS_TEST_JOURNEY_LOG' 2>/dev/null)" = "$SRV/log/journey-a.log" ]; then
  logs_ok=1
fi
{
  sudo cat "$SRV/log/journey-b.log" 2>/dev/null || true
  sudo cat "$SRV/log/journey-a.log" 2>/dev/null || true
} >"$WORK/journey.log"
pastes=$(grep -c -P '^(code|link)\t' "$WORK/journey.log" || true)
widest=$(cat "$WORK/journey.log" "$WORK/way-a.txt" | python3 -c 'import sys; print(max((len(l.rstrip("\n")) for l in sys.stdin), default=0))')
if [ -z "$logs_ok" ]; then
  check journey A02 fail "the journey log has 0 pastes and a widest line ≤72" "no journey log to trust: B's must hold its setup's commands, and A's agent's commands must carry the log's variable"
elif [ "$pastes" = 0 ] && [ "$widest" -le 72 ]; then
  check journey A02 pass "the journey log has 0 pastes and a widest line ≤72" "$widest columns"
else
  check journey A02 fail "the journey log has 0 pastes and a widest line ≤72" "$pastes paste(s); widest line $widest columns"
fi

# ---------------------------------------------------------------------------
# What happened, for whoever reads the failure.
# ---------------------------------------------------------------------------
{
  agent_b server status --json || true
  b_systemctl status --no-pager gruntas-host.service || true
  sudo journalctl _UID="$B_UID" --no-pager -n 200 || true
  on_b 'tail -n 200 $HOME/.gruntas/host.log' || true
} >"$WORK/b-diagnostics.txt" 2>&1
agent_a "gruntas machines --json" >"$WORK/a-machines.json" 2>&1 || true
sudo cp -r "$SRV/log" "$WORK/journey-logs" 2>/dev/null || true
sudo chown -R "$(id -u)" "$WORK" 2>/dev/null || true
timeout 5 bash -c 'printf "quit x\n" >"$1"' _ "$AG/in" || true

failed=$(awk -F'\t' '$3 == "fail"' "$RESULTS" | wc -l)
{
  echo "### The owner's run on Linux (R-ONB2-10): $(($(wc -l <"$RESULTS") - failed)) of $(wc -l <"$RESULTS") passed in $(since "$START") s${BY_HAND:-}"
  echo
  echo "| | Assertion | Fixed by | Why |"
  echo "|---|---|---|---|"
  awk -F'\t' '{ printf "| %s | %s | %s | %s |\n", ($3 == "pass" ? "✅" : "❌"), $4, $2, $5 }' "$RESULTS"
} | tee "$WORK/summary.md"
[ -n "${GITHUB_STEP_SUMMARY:-}" ] && cat "$WORK/summary.md" >>"$GITHUB_STEP_SUMMARY"
[ "$failed" = 0 ]
