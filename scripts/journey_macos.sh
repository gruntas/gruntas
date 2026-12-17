#!/usr/bin/env bash
# journey_macos.sh — the owner's run, replayed on macOS with real launchd
# (Onboarding A's D19, R-ONB2-10; ticket A10). The run and its assertions are
# journey_run.sh, the same as Linux's; journey_linux.sh's header says what
# happened to the owner and lists them. This sets macOS up for it.
#
# What differs from Linux, and why:
#   - B is the user this runs as, on a Mac that has never had gruntas. A
#     LaunchAgent lives in the gui domain of a logged-in user, and a hosted
#     Mac logs in only its own (`runner`): a user made here has no such
#     domain. So A is the user made here (`journey-a`), and its server runs
#     in the background, not under launchd; only B's is under test.
#   - The host is named DESKTOP-CI0001.localdomain with scutil.
#   - The agent's command sandbox is Seatbelt (sandbox-exec), a session of
#     its own with no terminal, stdin closed, the environment cut to the same
#     allowlist. TMPDIR stands where XDG_RUNTIME_DIR does on Linux: it is how
#     gruntas finds its server on macOS.
#   - The killed announcer of assertion 5 is its thread suspended through
#     Mach (thread_suspend), where Linux holds it in a ptrace stop.
#   - B's server has the registry's address and the release seams from
#     `launchctl setenv`, B's ssh sessions from ~/.ssh/environment.
#   - Assertion 6 stops the server with `launchctl bootout`.
#   - Assertion 7, the logout, is Linux's alone: a hosted Mac can't be logged
#     out of and go on running the job.
#
# It changes the machine it runs on: it makes a user, renames the host,
# turns on Remote Login, and installs gruntas for the user it runs as. So it
# runs only in CI or with JOURNEY_I_MEAN_IT=1, in a throwaway VM with a
# logged-in user, password-free sudo, and Xcode's command line tools; and
# never where that user already has gruntas.
#
#   JOURNEY_I_MEAN_IT=1 scripts/journey_macos.sh
#
# JOURNEY_BIN and JOURNEY_WORK are as in journey_linux.sh. Exits 0 only when
# every assertion passed.

set -euo pipefail
trap '[[ $- == *e* ]] && echo "journey_macos.sh: line $LINENO failed: $BASH_COMMAND" >&2' ERR

# shellcheck source=scripts/journey_common.sh
. "$(dirname "$0")/journey_common.sh"

PLATFORM="macOS ($(uname -m))"
OS=darwin
SERVICE=com.gruntas.host
STOP_WORDS="launchctl bootout"
# Seatbelt refuses a sandboxed `launchctl bootstrap` (job-creation), so bare
# gruntas there cannot restart the server: it says so, in this line (A16).
REPAIR_LINE="The server is down. Call the MCP tool gruntas_doctor with fix: true"
A_USER=journey-a
B_USER=$(id -un)
A_HOME=/Users/$A_USER
B_HOME=$HOME
B_UID=$(id -u)
B_DOMAIN=gui/$B_UID
PLIST=$B_HOME/Library/LaunchAgents/$SERVICE.plist

if [ "${CI:-}" != true ] && [ "${JOURNEY_I_MEAN_IT:-}" != 1 ]; then
  echo "journey_macos.sh makes a user, renames this Mac and turns on Remote Login: run it in CI or a throwaway VM, with JOURNEY_I_MEAN_IT=1" >&2
  exit 2
fi
if [ -e "$B_HOME/.gruntas" ] || [ -e "$PLIST" ] || [ -e "$B_HOME/.local/bin/gruntas" ]; then
  echo "journey_macos.sh: $B_USER already has gruntas, and the journey needs a machine that never had it" >&2
  exit 2
fi
for tool in sudo launchctl sandbox-exec codesign python3 perl ssh-keygen sysadminctl scutil; do
  command -v "$tool" >/dev/null || { echo "journey_macos.sh needs $tool" >&2; exit 2; }
done
sudo -n true || { echo "journey_macos.sh needs password-free sudo" >&2; exit 2; }
launchctl print "$B_DOMAIN" >/dev/null || { echo "journey_macos.sh: $B_USER is not logged in, so launchd has no $B_DOMAIN" >&2; exit 2; }

journey_begin
journey_build

sha256() { shasum -a 256 "$@"; }
# Apple Silicon kills a program whose bytes are not the ones signed.
resign() { codesign --force --sign - "$1" 2>/dev/null; }

A_ENV="GRUNTAS_API_URL=$API
TZ=UTC
GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/journey-a.log"
# B's sessions have this from ~/.ssh/environment, B's server from launchd,
# which gives it to every agent it starts in B's domain.
B_ENV="GRUNTAS_API_URL=$API
TZ=UTC
GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/journey-b.log
GRUNTAS_TEST_UPGRADE_RELEASES=$SRV/releases
GRUNTAS_TEST_UPGRADE_VERIFIER=accept
GRUNTAS_TEST_UPGRADE_CLOCK=$SRV/releases/clock"

# The shell files a hosted runner's user has, which put its toolchains' PATH
# and variables in every ssh session: set aside, as a new Mac has none.
B_RC=".bashrc .bash_profile .profile .zshenv"
cleanup() {
  set +e
  for p in "${HARNESS_PID:-}" "${A_SERVER_PID:-}"; do [ -n "$p" ] && sudo kill "$p" 2>/dev/null; done
  for p in "${REGISTRY_PID:-}" "${CLOCK_PID:-}" "${TAKE_PID:-}" "${BROWSER_PID:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done
  for f in $B_RC; do [ -f "$WORK/rc$f" ] && mv "$WORK/rc$f" "$B_HOME/$f"; done
  for kv in $B_ENV; do launchctl unsetenv "${kv%%=*}"; done
}
trap cleanup EXIT

# ---------------------------------------------------------------------------
# The machine: host name, sshd.
# ---------------------------------------------------------------------------
say "setting up the machine"
grep -q "$B_HOST" /etc/hosts || echo "127.0.0.1 $B_HOST" | sudo tee -a /etc/hosts >/dev/null
for f in $B_RC; do if [ -f "$B_HOME/$f" ]; then mv "$B_HOME/$f" "$WORK/rc$f"; fi; done
sudo scutil --set HostName "$B_HOST"
for _ in $(seq 50); do [ "$(hostname)" = "$B_HOST" ] && break; sleep 0.1; done
[ "$(hostname)" = "$B_HOST" ] || { echo "the host is still called $(hostname)" >&2; exit 1; }
# The stand-in registry's address and the release seams reach B's ssh
# sessions this way; nothing else is let through (see `sandbox`).
echo "PermitUserEnvironment yes" | sudo tee /etc/ssh/sshd_config.d/050-gruntas-journey.conf >/dev/null
sudo ssh-keygen -A
sudo launchctl enable system/com.openssh.sshd
sudo launchctl print system/com.openssh.sshd >/dev/null 2>&1 || sudo launchctl bootstrap system /System/Library/LaunchDaemons/ssh.plist
# Remote Login lets in the members of this group, where there is one.
if dscl . -read /Groups/com.apple.access_ssh >/dev/null 2>&1; then
  sudo dseditgroup -o edit -a "$B_USER" -t user com.apple.access_ssh
fi

sudo install -d -m 0755 "$OPT" "$OPT/v1" "$OPT/libexec"
sudo tee "$OPT/libexec/sandbox" >/dev/null <<'EOF'
#!/bin/bash
keep=(PATH LANG USER LOGNAME HOME TMPDIR TZ GRUNTAS_API_URL GRUNTAS_TEST_JOURNEY_LOG GRUNTAS_TEST_UPGRADE_RELEASES GRUNTAS_TEST_UPGRADE_VERIFIER GRUNTAS_TEST_UPGRADE_CLOCK CLAUDECODE)
args=()
for k in "${keep[@]}"; do
  [ -n "${!k:-}" ] && args+=("$k=${!k}")
done
while IFS='=' read -r k v; do
  case "$k" in LC_*) args+=("$k=$v") ;; esac
done < <(env)
# setsid, which macOS has no command for: forked first, since a process
# group's leader can't start a session. A caller's alarm ends the command too.
exec env -i "${args[@]}" /usr/bin/sandbox-exec -p '(version 1)(allow default)' \
  /usr/bin/perl -MPOSIX=setsid -e 'my $p = fork; if ($p) { $SIG{ALRM} = sub { kill "KILL", -$p; exit 142 }; waitpid $p, 0; exit($? & 127 ? 128 + ($? & 127) : $? >> 8) } setsid(); exec { $ARGV[0] } @ARGV or exit 127' -- "$@" </dev/null
EOF
# A command on a pseudo-terminal: macOS's own `script` wants a terminal on
# its stdin, which nothing here has.
sudo tee "$OPT/libexec/pty" >/dev/null <<'EOF'
#!/usr/bin/python3
import os, pty, select, sys
# Not pty.spawn: with its stdin at its end it waits for ever on macOS.
pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
status = None
while True:
    if select.select([fd], [], [], 0.1)[0]:
        try:
            data = os.read(fd, 65536)
        except OSError:
            data = b""
        if data:
            os.write(1, data)
            continue
        if status is None:
            status = os.waitpid(pid, 0)[1]
    if status is not None:
        sys.exit(os.waitstatus_to_exitcode(status))
    done, st = os.waitpid(pid, os.WNOHANG)
    if done:
        status = st
EOF
sudo chmod 0755 "$OPT/libexec/sandbox" "$OPT/libexec/pty"
SANDBOX=$OPT/libexec/sandbox

journey_releases

# ---------------------------------------------------------------------------
# The stand-in registry, and the users.
# ---------------------------------------------------------------------------
"$BIN/devregistry" -addr "127.0.0.1:$PORT" >"$WORK/registry.log" 2>&1 &
REGISTRY_PID=$!

for kv in $B_ENV; do launchctl setenv "${kv%%=*}" "${kv#*=}"; done

if ! id "$A_USER" >/dev/null 2>&1; then
  sudo sysadminctl -addUser "$A_USER" -home "$A_HOME" -shell /bin/bash -password "$(openssl rand -hex 16)" >"$WORK/a-user.txt" 2>&1
fi
[ -d "$A_HOME" ] || sudo createhomedir -c -u "$A_USER" >>"$WORK/a-user.txt" 2>&1
A_TMP=$(sudo -u "$A_USER" -H getconf DARWIN_USER_TEMP_DIR)

# A reaches B over ssh with its own key, B's host key already known (way A
# holds anything but a person to strict host keys).
sudo -u "$A_USER" mkdir -p "$A_HOME/.ssh"
sudo -u "$A_USER" chmod 700 "$A_HOME/.ssh"
sudo -u "$A_USER" ssh-keygen -q -t ed25519 -N '' -f "$A_HOME/.ssh/id_ed25519"
mkdir -p "$B_HOME/.ssh"
chmod 700 "$B_HOME/.ssh"
sudo cat "$A_HOME/.ssh/id_ed25519.pub" >>"$B_HOME/.ssh/authorized_keys"
chmod 600 "$B_HOME/.ssh/authorized_keys"
printf '%s\n' "$B_ENV" >"$B_HOME/.ssh/environment"
for _ in $(seq 100); do ssh-keyscan -t ed25519 localhost >"$WORK/known_hosts" 2>"$WORK/keyscan.err" && [ -s "$WORK/known_hosts" ] && break; sleep 0.2; done
[ -s "$WORK/known_hosts" ] || { cat "$WORK/keyscan.err" >&2; echo "sshd does not answer" >&2; exit 1; }
sudo -u "$A_USER" tee "$A_HOME/.ssh/known_hosts" <"$WORK/known_hosts" >/dev/null
say "A is $A_USER (uid $(id -u "$A_USER")), B is $B_USER (uid $B_UID)"

for _ in $(seq 100); do curl -fs "http://127.0.0.1:$PORT/" -o /dev/null && break; sleep 0.1; done

# as_a <command…>: a command as A in A's own login environment, no terminal.
as_a() {
  (cd / && sudo -u "$A_USER" -H env -i HOME="$A_HOME" USER="$A_USER" LOGNAME="$A_USER" PATH="$OPT/v1:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
    TMPDIR="$A_TMP" LANG=en_US.UTF-8 $A_ENV "$@" </dev/null)
}
# as_person_a <command line>: as A at a terminal: a person.
as_person_a() {
  as_a TERM=dumb "$OPT/libexec/pty" /bin/bash -c "$1"
}
# The agent's own program, on a pseudo-terminal. `exec -a`: a script runs as
# its interpreter, and gruntas knows a harness by its process's name.
agent_pty() {
  as_a TERM=dumb "$OPT/libexec/pty" /bin/bash -c "exec -a claude /bin/bash $OPT/libexec/claude"
}
# A has no launchd domain (the header says why), so its server runs here.
a_server() {
  as_a "$A_BEFORE" gruntas server run &
  A_SERVER_PID=$!
}
# b_ssh <command line>: over ssh, as B, no terminal, B's ssh environment,
# this call's stdin; on_b, with none.
b_ssh() {
  (cd / && sudo -u "$A_USER" -H ssh -T -o BatchMode=yes -o StrictHostKeyChecking=yes "$B_USER@localhost" "$@")
}
on_b() {
  b_ssh "$@" </dev/null
}
# on_b_tty <command line>: the same at a terminal: a person.
on_b_tty() {
  on_b "$OPT/libexec/pty /bin/bash -c '$1'"
}
# agent_b <args…>: gruntas on B, from an agent's shell there: sandboxed.
agent_b() {
  on_b "CLAUDECODE=1 perl -e 'alarm shift; exec @ARGV' 60 $SANDBOX \$HOME/.local/bin/gruntas $*"
}

# The person's own ssh from A to B works, unattended and strict, before
# gruntas is asked to use it.
if ! b_ssh true </dev/null 2>"$WORK/ssh-check.txt"; then
  cat "$WORK/ssh-check.txt" >&2
  echo "A cannot reach B over ssh" >&2
  exit 1
fi

# B's service, as launchd has it.
srv_pid() { launchctl print "$B_DOMAIN/$SERVICE" 2>/dev/null | awk '$1 == "pid" && $2 == "=" { p = $3 } END { print p + 0 }' || true; }
srv_active() { [ "$(srv_pid)" != 0 ]; }
srv_installed() { [ -f "$PLIST" ]; }
# bootout returns, the service gone from launchd, while the server still ends
# its work; `systemctl stop` waits for that, so this does.
srv_stop() {
  local pid
  pid=$(srv_pid)
  launchctl bootout "$B_DOMAIN/$SERVICE" || true
  for _ in $(seq 100); do ps -p "$pid" >/dev/null || return 0; sleep 0.1; done
  echo "journey: the server (pid $pid) still runs 10 s after bootout" >&2
  return 1
}
srv_diagnostics() {
  launchctl print "$B_DOMAIN/$SERVICE" || true
  cat "$PLIST" || true
  launchctl getenv GRUNTAS_API_URL || true
  if ! srv_active && srv_installed; then
    # Still down: whether launchd takes it from the agent's sandbox, and
    # from outside it.
    echo "bootstrap from the sandbox:"
    on_b "$SANDBOX launchctl bootstrap $B_DOMAIN $PLIST" && echo taken || echo "refused ($?)"
    launchctl bootout "$B_DOMAIN/$SERVICE" 2>/dev/null || true
    echo "bootstrap from outside it:"
    on_b "launchctl bootstrap $B_DOMAIN $PLIST" && echo taken || echo "refused ($?)"
  fi
}

# The announcer's thread, found by its name in the server's task and
# suspended through Mach, which root may do to a program that is not Apple's
# own. It stays so until it is resumed or the process ends.
# freeze_announcer <pid>: 1 when that server has no such thread.
sudo tee "$OPT/libexec/thread" >/dev/null <<'EOF'
#!/usr/bin/python3
import ctypes, sys
act, pid, name = sys.argv[1], int(sys.argv[2]), sys.argv[3].encode()
lib = ctypes.CDLL(None)
u32, ptr = ctypes.c_uint32, ctypes.POINTER
me = u32.in_dll(lib, "mach_task_self_")
task, threads, n = u32(), ptr(u32)(), u32()
kr = lib.task_for_pid(me, pid, ctypes.byref(task))
if kr:
    sys.exit("task_for_pid: %d" % kr)
kr = lib.task_threads(task, ctypes.byref(threads), ctypes.byref(n))
if kr:
    sys.exit("task_threads: %d" % kr)
names = []
for i in range(n.value):
    # THREAD_EXTENDED_INFO: 48 bytes of times and states, then the name.
    info, count = (ctypes.c_char * 112)(), u32(28)
    if lib.thread_info(u32(threads[i]), 5, info, ctypes.byref(count)):
        continue
    named = info.raw[48:].split(b"\0")[0]
    names.append(named.decode(errors="replace"))
    if named == name:
        kr = getattr(lib, "thread_" + act)(u32(threads[i]))
        if kr:
            sys.exit("thread_%s: %d" % (act, kr))
        print(act, names[-1])
        sys.exit(0)
print("no thread", name.decode(), "among", names)
sys.exit(3)
EOF
sudo chmod 0755 "$OPT/libexec/thread"
freeze_announcer() {
  local rc=0
  FROZEN=$1
  sudo "$OPT/libexec/thread" suspend "$1" gruntas-presence >"$WORK/freezer.log" 2>&1 || rc=$?
  [ "$rc" != 3 ] || return 1
  [ "$rc" = 0 ] || { cat "$WORK/freezer.log" >&2; echo "the announcer could not be frozen" >&2; exit 1; }
}
thaw_announcer() {
  # Gone with its server, where the fix restarted it.
  sudo "$OPT/libexec/thread" resume "$FROZEN" gruntas-presence >>"$WORK/freezer.log" 2>&1 || true
}

# 7, the logout, is Linux's alone.
assert_logout() { :; }

on_b 'id; env | sort' >"$WORK/b-ssh-env.txt" 2>&1 || true
on_b "$SANDBOX env" >"$WORK/b-sandbox-env.txt" 2>&1 || true

# shellcheck source=scripts/journey_run.sh
. "$ROOT/scripts/journey_run.sh"
