#!/usr/bin/env bash
# journey_linux.sh — the owner's run, replayed on Linux with real systemd
# (Onboarding A's D19, R-ONB2-10; ticket A09). The run and its assertions are
# journey_run.sh, which journey_macos.sh shares; this sets Linux up for it.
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

# shellcheck source=scripts/journey_common.sh
. "$(dirname "$0")/journey_common.sh"

PLATFORM=Linux
OS=linux
SERVICE=gruntas-host.service
STOP_WORDS="systemctl --user stop"
A_USER=journey-a
B_USER=ada

if [ "${CI:-}" != true ] && [ "${JOURNEY_I_MEAN_IT:-}" != 1 ]; then
  echo "journey_linux.sh creates users, renames this host and starts sshd: run it in CI or a throwaway VM, with JOURNEY_I_MEAN_IT=1" >&2
  exit 2
fi
for tool in sudo systemctl loginctl script python3 ssh-keygen; do
  command -v "$tool" >/dev/null || { echo "journey_linux.sh needs $tool" >&2; exit 2; }
done
sudo -n true || { echo "journey_linux.sh needs password-free sudo" >&2; exit 2; }

journey_begin
journey_build

sha256() { sha256sum "$@"; }
# Linux runs a binary whatever its bytes were when it was linked.
resign() { :; }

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
  [ -n "${BROWSER_PID:-}" ] && kill "$BROWSER_PID" 2>/dev/null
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
journey_releases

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
# The agent's own program, on a pseudo-terminal.
agent_pty() {
  as_a TERM=dumb script -qefc "$OPT/libexec/claude" /dev/null
}
a_server() { as_a "$A_BEFORE" gruntas server install --format human; }
# b_ssh <command line>: over ssh, as B, no terminal, B's ssh environment,
# this call's stdin; on_b, with none.
b_ssh() {
  sudo -u "$A_USER" -H ssh -T -o BatchMode=yes "$B_USER@localhost" "$@"
}
on_b() {
  b_ssh "$@" </dev/null
}
# on_b_tty <command line>: the same at a terminal: a person.
on_b_tty() {
  on_b "script -qec '$1' /dev/null"
}
# agent_b <args…>: gruntas on B, from an agent's shell there: sandboxed.
agent_b() {
  on_b "CLAUDECODE=1 timeout 60 $SANDBOX \$HOME/.local/bin/gruntas $*"
}

# B's service, as systemd has it.
b_systemctl() {
  sudo -u "$B_USER" env XDG_RUNTIME_DIR="/run/user/$B_UID" systemctl --user "$@"
}
srv_active() { b_systemctl is-active --quiet "$SERVICE"; }
srv_installed() { b_systemctl cat "$SERVICE" >/dev/null 2>&1; }
srv_pid() { b_systemctl show -p MainPID --value "$SERVICE" 2>/dev/null || echo 0; }
srv_stop() { b_systemctl stop "$SERVICE"; }
srv_diagnostics() {
  b_systemctl status --no-pager "$SERVICE" || true
  sudo journalctl _UID="$B_UID" --no-pager -n 200 || true
}

# The announcer's thread held in a ptrace stop until the freezer is killed
# (the thread then runs on) or the process ends. freeze_announcer <pid>: 1
# when that server has no such thread.
freeze_announcer() {
  local tid
  tid=$(sudo grep -l -x 'gruntas-presenc' /proc/"$1"/task/*/comm 2>/dev/null | head -1 | cut -d/ -f5 || true)
  [ -n "$tid" ] || return 1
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
}
thaw_announcer() {
  sudo kill "$FREEZER_PID" 2>/dev/null || true
  FREEZER_PID=""
}

# 7. The server survives a logout, linger on: B's sessions, one held open
# for it, all ended.
assert_logout() {
  by_hand
  b_ssh 'sleep 300' </dev/null >/dev/null 2>&1 &
  HELD=$!
  sleep 2
  before=$(srv_pid)
  ended=0
  for s in $(loginctl show-user "$B_USER" -p Sessions --value 2>/dev/null); do
    sudo loginctl terminate-session "$s" && ended=$((ended + 1))
  done
  kill "$HELD" 2>/dev/null || true
  sleep 3
  left=$(loginctl show-user "$B_USER" -p Sessions --value 2>/dev/null || true)
  after=$(srv_pid)
  if [ "$ended" = 0 ] || [ -n "$left" ]; then
    check logout A02 fail "the server survives a logout" "no logout happened: $ended session(s) ended, still open: ${left:-none}"
  elif [ "${before:-0}" != 0 ] && [ "$before" = "$after" ] && srv_active; then
    check logout A02 pass "the server survives a logout" "$ended session(s) ended; pid $after still serving"
  else
    check logout A02 fail "the server survives a logout" "server pid before the logout ${before:-none}, after ${after:-none}"
  fi
}

on_b 'id; env | sort' >"$WORK/b-ssh-env.txt" 2>&1 || true
on_b "$SANDBOX env" >"$WORK/b-sandbox-env.txt" 2>&1 || true

# shellcheck source=scripts/journey_run.sh
. "$ROOT/scripts/journey_run.sh"
