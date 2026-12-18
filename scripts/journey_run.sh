# shellcheck shell=bash
# journey_run.sh — the owner's run itself, from A's sign-in to the summary
# (Onboarding A's D19, R-ONB2-10): sourced by journey_linux.sh and
# journey_macos.sh once their platform is set up, so both hold the product to
# the same assertions. journey_common.sh lists what they define for it.

# ---------------------------------------------------------------------------
# The person's browser (crates/gruntas/examples/journey_browser.rs): signed
# in at the stand-in, it signs A in through A's add link and pairs as the
# person's first approver, pinned on A (D12, D9); later it approves B's
# link once, as /add does. The journey hands it each link through files in
# $BROWSER, where it says how each went (first.json, add.json).
# ---------------------------------------------------------------------------
BROWSER=$WORK/browser
mkdir -p "$BROWSER"
"$BIN/examples/journey_browser" "$API" "krowk_sk_journey#browser" "$BROWSER" >"$WORK/browser.log" 2>&1 &
BROWSER_PID=$!
# browser_said <file> <seconds>: the browser's word on a step, once written.
browser_said() {
  local until=$(($(date +%s) + $2))
  until [ -s "$BROWSER/$1" ] || [ "$(date +%s)" -ge "$until" ]; do sleep 0.2; done
  cat "$BROWSER/$1" 2>/dev/null || true
}
# The add link a screen shows, or nothing.
link_in() { grep -o 'https://gruntas.com/add#[a-z0-9-]*' "$1" | head -1 || true; }

# ---------------------------------------------------------------------------
# A, already joined: the person's first-ever machine, signed in through its
# own add link (B08: off a terminal, setup prints the link and its server
# holds the wait), in the browser that then pairs as the person's first
# approver, its approval key pinned on A with the pairing as witness. Its
# server installed, and renamed twice so `studio` is a former name of one of
# the person's machines.
# ---------------------------------------------------------------------------
say "A: signing in through its link"
# A's own setup is before the journey: its sign-in link is not one the
# journey puts the person through, so its events go to a log of their own.
A_BEFORE="GRUNTAS_TEST_JOURNEY_LOG=$SRV/log/before-a.log"
as_a "$A_BEFORE" GRUNTAS_DEVICE_NAME=owner-desktop gruntas setup --no-plugins --format human >"$WORK/a-setup-1.txt" 2>&1 || true
a_link=$(link_in "$WORK/a-setup-1.txt")
[ -n "$a_link" ] || { cat "$WORK/a-setup-1.txt"; echo "A's setup showed no add link" >&2; exit 1; }
# The server holds the wait setup left (D14): it signs A in, registers it
# and pairs the browser.
a_server >"$WORK/a-server.txt" 2>&1 || true
printf '%s\n' "$a_link" >"$BROWSER/a.link"
first=$(browser_said first.json 150)
printf '%s' "$first" | grep -q '"ok":true' || { cat "$WORK/a-setup-1.txt" "$WORK/browser.log"; echo "the browser did not sign A in and pair: ${first:-nothing said}" >&2; exit 1; }
# A signed in, its browser listed and pinned: what A's server did with the
# wait, held to it before the journey goes on.
pinned=""
for _ in $(seq 150); do
  if as_a gruntas devices --json 2>/dev/null | python3 -c '
import json, sys
kinds = [d["kind"] for d in json.load(sys.stdin)["data"]["devices"]]
sys.exit(0 if kinds.count("device") == 1 and kinds.count("browser") == 1 else 1)' &&
    sudo cat "$A_HOME/.gruntas/config.json" 2>/dev/null | python3 -c 'import json,sys; sys.exit(0 if json.load(sys.stdin).get("approverPins") else 1)'; then
    pinned=1
    break
  fi
  sleep 0.2
done
[ -n "$pinned" ] || { as_a gruntas devices --json >&2 || true; cat "$WORK/browser.log"; echo "A is not signed in with its browser listed and pinned" >&2; exit 1; }
as_a "$A_BEFORE" GRUNTAS_DEVICE_NAME=owner-desktop GRUNTAS_TEST_SETUP_WAIT_SECS=2 gruntas setup --no-plugins --format human >"$WORK/a-setup-2.txt" 2>&1 \
  || { cat "$WORK/a-setup-2.txt"; echo "A's setup did not finish" >&2; exit 1; }
for _ in $(seq 150); do
  as_a gruntas server status --json 2>/dev/null | python3 -c 'import json,sys; sys.exit(0 if json.load(sys.stdin)["data"]["running"] else 1)' && break
  sleep 0.2
done
a_name=$(as_a gruntas devices --json 2>/dev/null | python3 -c '
import json, sys
for d in json.load(sys.stdin)["data"]["devices"]:
    if d["kind"] == "device" and d.get("this_device"):
        print(d["name"]); break' 2>/dev/null || true)
as_person_a "$A_BEFORE gruntas machines rename ${a_name:-owner-desktop} studio" >"$WORK/a-rename.txt" 2>&1
as_person_a "$A_BEFORE gruntas machines rename studio laptop" >>"$WORK/a-rename.txt" 2>&1
say "A: joined as laptop, formerly studio; its browser can approve"

# ---------------------------------------------------------------------------
# The agent on A: a stand-in for Claude Code with a person at it. It runs
# on a pseudo-terminal (`agent_pty`), under the name `claude`, registers its
# session through the plugin's SessionStart hook (so gruntas reads it as
# attended), then runs each command it is handed in the sandbox: no
# terminal, stdin closed. Commands come through a FIFO; each one's output
# and exit code land beside it.
# ---------------------------------------------------------------------------
AG=$WORK/agent
mkdir -p "$AG"
chmod 1777 "$AG"
mkfifo -m 0666 "$AG/in"
sudo tee "$OPT/libexec/claude" >/dev/null <<EOF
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
sudo chmod 0755 "$OPT/libexec/claude"
agent_pty >"$WORK/harness.log" 2>&1 &
HARNESS_PID=$!
for _ in $(seq 100); do [ -f "$AG/ready" ] && break; sleep 0.1; done
[ "$(cat "$AG/ready" 2>/dev/null)" = 0 ] || { cat "$AG/hook.out" "$WORK/harness.log"; echo "the agent's session did not register" >&2; exit 1; }

# ---------------------------------------------------------------------------
# The join, by the link (the onboarding-link spec, D7, D19), with an upgrade
# out for it to meet: on B, the install line (scripts/install.sh, from this
# run's own release of V1), then the setup it ends in, off a terminal, which
# prints the add link and leaves the wait to B's server (D14); the person
# opens the link in their browser, paired and pinned on A, and approves it
# once. Nothing else is done by hand: no code, no question, nothing on A.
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
  local until=$(($(date +%s) + 240))
  while [ ! -f "$WORK/take.stop" ] && [ "$(date +%s)" -lt "$until" ]; do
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
# The install line's own release: V1's archive, its checksums and the skill,
# where the installer is pointed (GRUNTAS_INSTALL_BASE_URL, its test seam
# for a release that is not on GitHub).
publish "$V1"
cp "$ROOT/skills/gruntas/SKILL.md" "$SRV/releases/v$V1/SKILL.md"
sudo install -m 0755 "$ROOT/scripts/install.sh" "$OPT/libexec/install.sh"
chmod -R a+rX "$SRV/releases"
say "$V2 published; the join: the install line on B, and its link approved once"
JOIN_START=$(date +%s)
# The install line as `curl … | bash` runs it, from B's own shell, its
# setup run the way the installer runs it: by absolute path, stdin closed
# (no terminal here). Kept apart so B's setup screen is measured alone.
set +e
on_b "GRUNTAS_INSTALL_BASE_URL=file://$SRV/releases/v$V1 GRUNTAS_VERSION=$V1 GRUNTAS_LEAN=0 GRUNTAS_NO_SETUP=1 bash $OPT/libexec/install.sh" >"$WORK/b-install.txt" 2>&1
INSTALL_CODE=$?
on_b '$HOME/.local/bin/gruntas setup' >"$WORK/b-setup.txt" 2>&1
SETUP_CODE=$?
set -e
say "the install line exited $INSTALL_CODE, its setup $SETUP_CODE, after $(since "$JOIN_START")s"
sed 's/^/    | /' "$WORK/b-install.txt" "$WORK/b-setup.txt"
b_link=$(link_in "$WORK/b-setup.txt")
# The person opens it in their browser, paired and pinned on A, and adds B.
[ -n "$b_link" ] && printf '%s\n' "$b_link" >"$BROWSER/b.link"

# 1. B is on A's board within 90 s of the install line's start, the
# install, the approval and the join included. The join is over when B's
# server has ended the wait setup left it: B holds its key and the kept
# wait is gone.
entry=""
JOIN_END=""
while [ "$(since "$JOIN_START")" -lt 90 ]; do
  if [ -z "$JOIN_END" ] && on_b 'test -s $HOME/.gruntas/credentials.json && test ! -e $HOME/.gruntas/add-link.json' 2>/dev/null; then
    JOIN_END=$(date +%s)
  fi
  entry=$(b_on_board) && [ "$(field "$entry" online)" = True ] && break
  entry=""
  sleep 1
done
JOIN_TOOK=$(( ${JOIN_END:-$(date +%s)} - JOIN_START ))
[ -n "$JOIN_END" ] || JOIN_END=$(date +%s)
if [ -n "$entry" ]; then
  check board A02 pass "B is on A's board within 90 s" "online $(since "$JOIN_START") s after the install line began (joined after $JOIN_TOOK s)"
else
  last=$(agent_a "gruntas machines --json" 2>/dev/null | python3 -c 'import json,sys; print(", ".join("%s (%s)" % (m.get("handle") or m.get("name"), "online" if m.get("online") else "offline") for m in json.load(sys.stdin).get("machines", [])))' 2>/dev/null || true)
  check board A02 fail "B is on A's board within 90 s" "not online 90 s after the install line began (install exit $INSTALL_CODE, setup exit $SETUP_CODE, link ${b_link:+shown}${b_link:-not shown}, browser: $(cat "$BROWSER/add.json" 2>/dev/null | tr -d '\n' | cut -c1-160)); A's board lists: ${last:-nothing}"
fi

# What 9 holds (below, once the log is read): by the link, B showed its
# link once, and the person approved it once in a browser already pinned
# (one act signed, sent to their machines).
added=$(browser_said add.json 5)
link_ok=$(B_ADDED="$added" python3 - "$WORK/b-setup.txt" <<'EOF2'
import json, os, re, sys
screen = open(sys.argv[1]).read()
shown = len(re.findall(r"https://gruntas\.com/add#", screen))
try:
    a = json.loads(os.environ["B_ADDED"])
except Exception:
    a = {}
why = []
if shown != 1:
    why.append("B showed its link %d times" % shown)
if not a.get("ok"):
    why.append("the browser did not add it: %s" % (a.get("error") or "nothing said"))
if a.get("approvals") != 1:
    why.append("%s approvals signed" % a.get("approvals", "no"))
print("pass" if not why else "fail " + "; ".join(why))
EOF2
)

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

# 3. A clean name: what A's board and B's own screens call B.
shown=""
[ -n "$entry" ] && shown=$(field "$entry" handle) && [ -z "$shown" ] && shown=$(field "$entry" name)
[ -z "$shown" ] && shown=$(agent_a "gruntas devices --json" 2>/dev/null | python3 -c '
import json, sys
for d in json.load(sys.stdin)["data"]["devices"]:
    if d["kind"] == "device" and not d.get("this_device"):
        print(d["name"]); break' 2>/dev/null || true)
raw=$(cat "$WORK/b-install.txt" "$WORK/b-setup.txt" | grep -ci -e desktop-ci0001 -e localdomain || true)
if [ -n "$shown" ] && [[ "$shown" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [[ ! "$shown" =~ desktop|ci0001|localdomain ]] && [ "$raw" = 0 ]; then
  check name A06 pass "B's name is clean" "$shown"
else
  check name A06 fail "B's name is clean" "B is called '${shown:-nothing}'; B's screens name the raw host name on $raw line(s)"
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
  srv_active && return
  say "B has no server running: started by hand, as the owner did"
  on_b_tty '$HOME/.local/bin/gruntas server install' >>"$WORK/b-by-hand.txt" 2>&1 || true
  for _ in $(seq 60); do srv_active && break; sleep 0.5; done
  BY_HAND=" (B's server started by hand where the product left none)"
}
by_hand

# 5. The announcer killed: its thread (gruntas-presence) in B's server
# frozen (`freeze_announcer`), and nothing else. The server answers, the announcer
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
# doctor_fix: B's agent calls the MCP tool gruntas_doctor {fix:true}, which
# runs outside its sandbox, as Claude Code's MCP servers do; the reply.
doctor_fix() {
  printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"journey","version":"1"}}}' \
    '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"gruntas_doctor","arguments":{"fix":true}}}' |
    b_ssh 'perl -e "alarm 60; exec @ARGV" $HOME/.local/bin/gruntas-mcp' 2>&1 | grep '"id":2' || true
}
# tool_ok <reply>: yes when the tool answered and did not fail.
tool_ok() {
  printf %s "$1" | python3 -c 'import json,sys
try: r=json.loads(sys.stdin.read()); print("yes" if "result" in r and not r["result"].get("isError") else "no")
except Exception: print("no")'
}
b_offline() { local e; e=$(b_on_board || true); [ -z "$e" ] || [ "$(field "$e" online)" != True ]; }
pid=$(srv_pid)
if [ "${pid:-0}" != 0 ] && freeze_announcer "$pid"; then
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
  reply=$(doctor_fix)
  printf '%s\n' "$reply" >"$WORK/b-gruntas-doctor.json"
  tool_ok=$(tool_ok "$reply")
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
  thaw_announcer
  if [ -n "$healed" ]; then
    check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "harness: the control failed, B came back on A's board with no fix, so a pass would prove nothing"
  elif [ "$tool_ok" = yes ] && [ -n "$back" ]; then
    check doctor_fix A05 pass "gruntas_doctor {fix:true} has B announced within 30 s" "offline 30 s with no fix; seen $((seen - called)) s after the call, back after $took s"
  else
    check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "tool: $(printf %s "$reply" | cut -c1-160); B seen since the call: ${back:-no} (lastSeen ${seen:-none}, called $called)"
  fi
  by_hand
else
  check doctor_fails A03 fail "doctor fails with the announcer killed" "B's server (pid ${pid:-none}) has no announcer thread to kill"
  check doctor_fix A05 fail "gruntas_doctor {fix:true} has B announced within 30 s" "B's server has no announcer thread"
fi

# 6. The service manager's own stop, then bare gruntas has it back within
# 15 s. Where the platform's sandbox refuses the restart (REPAIR_LINE set:
# macOS, whose Seatbelt denies `launchctl bootstrap`), bare gruntas must say
# so instead, on stderr, in exactly that one line, with its stdout and exit
# code as with the server up; and gruntas_doctor {fix:true} must then have
# the server serving within 15 s of the call. Both, or it fails (PO decision
# 1 on A16). Linux: bare gruntas alone; the fallback does not count there.
RESTORE="after $STOP_WORDS, bare gruntas restores it within 15 s"
[ -z "${REPAIR_LINE:-}" ] || RESTORE="after $STOP_WORDS, bare gruntas says the repair, and gruntas_doctor {fix:true} restores it within 15 s"
if srv_installed; then
  if [ -n "${REPAIR_LINE:-}" ]; then
    # What bare gruntas says with the server up, to hold the down one's to.
    set +e
    agent_b "" >"$WORK/b-bare-up.out" 2>"$WORK/b-bare-up.err"
    up_rc=$?
    set -e
  fi
  stopped=1
  srv_stop || stopped=""
  # Stopped, or a server that never went down would pass for one brought back.
  for _ in $(seq 50); do srv_active || break; sleep 0.2; done
  if srv_active; then stopped=""; fi
  from=$(date +%s)
  # What the server left for restart-on-use to read, for a failure's reader.
  on_b 'cat $HOME/.gruntas/server.json' >"$WORK/b-server-stopped.json" 2>&1 || true
  # Bare: no flag at all. `--format human` is the short greeting, which
  # returns before any command's restart-on-use.
  set +e
  agent_b "" >"$WORK/b-bare.out" 2>"$WORK/b-bare.err"
  bare_rc=$?
  set -e
  cat "$WORK/b-bare.err" "$WORK/b-bare.out" >"$WORK/b-bare.txt"
  bare_said=$(head -3 "$WORK/b-bare.txt" | tr '\n' ' ' | cut -c1-200)
  if [ -z "${REPAIR_LINE:-}" ]; then
    back=""
    while [ "$(since "$from")" -lt 15 ]; do
      # The manager's word only: a gruntas command here could restart it itself.
      if srv_active; then
        back=1
        break
      fi
      sleep 1
    done
    if [ -z "$stopped" ]; then
      check restore A02 fail "$RESTORE" "harness: the server was still running 10 s after the stop"
    elif [ -n "$back" ]; then
      check restore A02 pass "$RESTORE" "after $(since "$from") s"
    else
      check restore A02 fail "$RESTORE" "still stopped 15 s after bare gruntas; it said: $bare_said"
    fi
  else
    # The line, alone on stderr, behind the warning's mark (`! `, uncoloured
    # off a terminal).
    said_ok=""
    if [ "$(wc -l <"$WORK/b-bare.err" | tr -d ' ')" = 1 ] && grep -qxF -e "$REPAIR_LINE" -e "! $REPAIR_LINE" "$WORK/b-bare.err"; then
      said_ok=1
    fi
    same=""
    if cmp -s "$WORK/b-bare-up.out" "$WORK/b-bare.out" && [ "$bare_rc" = "$up_rc" ]; then same=1; fi
    itself=""
    if srv_active; then itself=" (bare gruntas brought it back itself)"; fi
    # The call in the background, the manager watched meanwhile: 15 s from
    # the call, however long the tool takes to answer.
    called=$(date +%s)
    doctor_fix >"$WORK/b-gruntas-doctor-down.json" &
    fixer=$!
    back=""
    while [ "$(since "$called")" -le 15 ]; do
      if srv_active; then
        back=$(since "$called")
        break
      fi
      sleep 0.5
    done
    wait "$fixer" || true
    reply=$(cat "$WORK/b-gruntas-doctor-down.json")
    if [ -z "$stopped" ]; then
      check restore A02 fail "$RESTORE" "harness: the server was still running 10 s after the stop"
    elif [ -n "$said_ok" ] && [ -n "$same" ] && [ -n "$back" ]; then
      check restore A02 pass "$RESTORE" "bare gruntas said the repair on stderr, exit $bare_rc as when up; serving $back s after the call"
    else
      why=""
      [ -n "$said_ok" ] || why="stderr was not the one line: $(tr '\n' ' ' <"$WORK/b-bare.err" | cut -c1-160)${itself}; "
      [ -n "$same" ] || why="${why}stdout or exit code not as with the server up (exit $bare_rc, up $up_rc); "
      [ -n "$back" ] || why="${why}still stopped 15 s after gruntas_doctor {fix:true} (tool ok: $(tool_ok "$reply")): $(printf %s "$reply" | cut -c1-160)"
      check restore A02 fail "$RESTORE" "${why%; }"
    fi
  fi
else
  check restore A02 fail "$RESTORE" "B has no $SERVICE: the join installed no server"
fi

# 7. It survives a logout, where the platform can be logged out of.
assert_logout

# 8. The journey log: 0 pastes, the widest line shown ≤72. Each user's log is 0600,
# so read as root. 0 must mean something: B's log must hold its setup's
# service-manager commands, and A's agent's commands must carry the log's
# variable (nothing B's join does runs on A's command line, so A's log may
# well not exist). By the link, B shows its link once and the person opens
# it to approve: that one `link` record is the approval, not a paste (9
# holds it to one). Any other link, and any code, is a paste.
logs_ok=""
if sudo test -s "$SRV/log/journey-b.log" && sudo grep -q $'^command\t' "$SRV/log/journey-b.log" &&
  [ "$(agent_a 'printenv GRUNTAS_TEST_JOURNEY_LOG' 2>/dev/null)" = "$SRV/log/journey-a.log" ]; then
  logs_ok=1
fi
{
  sudo cat "$SRV/log/journey-b.log" 2>/dev/null || true
  sudo cat "$SRV/log/journey-a.log" 2>/dev/null || true
} >"$WORK/journey.log"
codes=$(grep -c -E $'^code\t' "$WORK/journey.log" || true)
links=$(grep -c -E $'^link\t' "$WORK/journey.log" || true)
b_links=$(sudo grep -c -E $'^link\t' "$SRV/log/journey-b.log" 2>/dev/null || true)
b_questions=$(sudo grep -c -E $'^question\t' "$SRV/log/journey-b.log" 2>/dev/null || true)
pastes=$((codes + links - (b_links > 0 ? 1 : 0)))
# The log's `command` records are what gruntas ran on the person's behalf,
# never shown, so not measured (PO decision 2 on A10): only what is shown is,
# here B's setup screen (the installer's own lines are the installer's).
widest=$({ grep -v $'^command\t' "$WORK/journey.log" || true; } | cat - "$WORK/b-setup.txt" | python3 -c 'import sys; print(max((len(l.rstrip("\n")) for l in sys.stdin), default=0))')
if [ -z "$logs_ok" ]; then
  check journey A02 fail "the journey log has 0 pastes and the widest line shown is ≤72" "no journey log to trust: B's must hold its setup's commands, and A's agent's commands must carry the log's variable"
elif [ "$pastes" = 0 ] && [ "$widest" -le 72 ]; then
  check journey A02 pass "the journey log has 0 pastes and the widest line shown is ≤72" "$widest columns"
else
  check journey A02 fail "the journey log has 0 pastes and the widest line shown is ≤72" "$pastes paste(s) ($codes code(s), $links link(s) of which B's $b_links); widest line $widest columns"
fi

# 9. From what B's link and the log say: by the link, one approval, no code
# typed and no question asked on B (R-ONB2-11).
what="B joined by its link: shown once, one approval, 0 codes typed, 0 questions on B"
if [ "$link_ok" = pass ] && [ -n "$logs_ok" ] && [ "$codes" = 0 ] && [ "$b_questions" = 0 ] && [ "$b_links" = 1 ]; then
  check link B11 pass "$what" "$(printf %s "$added" | python3 -c 'import json,sys; a=json.load(sys.stdin); print("one act signed, sent to %d of %d machine(s)" % (a["sent"], a["machines"]))' 2>/dev/null)"
else
  why="${link_ok#fail }"
  [ "$link_ok" = pass ] && why=""
  check link B11 fail "$what" "${why:+$why; }$codes code(s) typed, $b_questions question(s) and $b_links link record(s) on B"
fi

# ---------------------------------------------------------------------------
# What happened, for whoever reads the failure.
# ---------------------------------------------------------------------------
{
  agent_b server status --json || true
  srv_diagnostics || true
  on_b 'tail -n 200 $HOME/.gruntas/host.log' || true
} >"$WORK/b-diagnostics.txt" 2>&1
agent_a "gruntas machines --json" >"$WORK/a-machines.json" 2>&1 || true
sudo cp -r "$SRV/log" "$WORK/journey-logs" 2>/dev/null || true
sudo chown -R "$(id -u)" "$WORK" 2>/dev/null || true
bounded 5 bash -c 'printf "quit x\n" >"$1"' _ "$AG/in" || true

failed=$(awk -F'\t' '$3 == "fail" { n++ } END { print n + 0 }' "$RESULTS")
{
  echo "### The owner's run on $PLATFORM (R-ONB2-10): $(($(wc -l <"$RESULTS") - failed)) of $(($(wc -l <"$RESULTS"))) passed in $(since "$START") s${BY_HAND:-}"
  echo
  echo "| | Assertion | Fixed by | Why |"
  echo "|---|---|---|---|"
  awk -F'\t' '{ printf "| %s | %s | %s | %s |\n", ($3 == "pass" ? "✅" : "❌"), $4, $2, $5 }' "$RESULTS"
} | tee "$WORK/summary.md"
[ -n "${GITHUB_STEP_SUMMARY:-}" ] && cat "$WORK/summary.md" >>"$GITHUB_STEP_SUMMARY"
[ "$failed" = 0 ]
