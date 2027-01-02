#!/usr/bin/env bash
# The shell's restart rules on a real systemd (design 9.5.6): the safe desktop
# (OnFailure=) shows only once systemd gives up on pikko-shell.service, never on
# a failure it is about to retry, and a shell that only starts slowly is given
# the time it needs.
#
# Run as root on a machine whose PID 1 is systemd (CI: a GitHub-hosted runner):
#   sudo bash desktop/session/tests/shell-restart.sh
#
# 1. The shipped numbers: three start timeouts, with the waits between them,
#    fit in the start-limit window, so a shell that hangs before READY=1 still
#    ends in the card.
# 2. The behaviour: the shipped unit as a system unit (a user manager applies
#    the same rules), with a stub in place of pikko-shell and the timeout and the
#    window scaled down by the same factor. Every other line is the shipped one.
#    - one failed start, then a good one: the card never shows;
#    - a start slower than before but inside the timeout: it is let through;
#    - a shell that always crashes: the card shows once, after the third start;
#    - a shell that never says READY=1: the same, after three timeouts.
set -euo pipefail
cd "$(dirname "$0")/../../.."
U=desktop/session/data/units/pikko-shell.service
[ "$(id -u)" = 0 ] || { echo "shell-restart: run as root" >&2; exit 2; }
[ -d /run/systemd/system ] || { echo "shell-restart: PID 1 is not systemd" >&2; exit 2; }
fails=0
fail() { echo "FAIL: $*" >&2; fails=$((fails + 1)); }
key() { sed -n "s/^$2=//p" "$1" | tail -n 1; }

# ----------------------------------------------------------- 1. the numbers
burst="$(key "$U" StartLimitBurst)" interval="$(key "$U" StartLimitIntervalSec)"
timeout="$(key "$U" TimeoutStartSec)" rsec="$(key "$U" RestartSec)"
# The start that systemd refuses comes RestartSec after the last timeout: it
# must still be inside the window, or systemd keeps trying and never gives up.
need=$((burst * (timeout + rsec)))
echo "shell-restart: $(systemctl --version | head -n 1)"
echo "shell-restart: $burst starts, ${timeout}s start timeout, ${rsec}s between, window ${interval}s (the refused start comes at ${need}s)"
[ "$interval" -gt "$need" ] ||
  fail "StartLimitIntervalSec=$interval: after $burst hung starts the next one comes at ${need}s, outside the window, so the start limit is never hit and the card never shows"
[ "$(key "$U" RestartMode)" = direct ] ||
  fail "RestartMode=direct is missing: OnFailure= (the card) would fire on every failure systemd is about to retry"

# --------------------------------------------------------- 2. the behaviour
# Scaled: 1 s of the stub's time stands for SCALE s of the shell's (the
# timeout rounded up, the window and RestartSec down, so the margin only shrinks).
SCALE=10
t_timeout=$(((timeout + SCALE - 1) / SCALE)) t_interval=$((interval / SCALE)) t_rsec_ms=$((rsec * 1000 / SCALE))
T="$(mktemp -d /run/pikko-shell-restart.XXXXXX)"
SH=pikko-restart-test-shell.service SAFE=pikko-restart-test-safe.service
cleanup() {
  systemctl stop "$SH" "$SAFE" 2>/dev/null || true
  systemctl reset-failed "$SH" "$SAFE" 2>/dev/null || true
  rm -f "/run/systemd/system/$SH" "/run/systemd/system/$SAFE"
  systemctl daemon-reload
  rm -rf "$T"
}
trap cleanup EXIT

# The stub: MODE is good (READY=1 after DELAY s), crash (exits 1), hang
# (never READY=1) or crash-once (crashes on its first start, then good). It is
# the main process itself (exec), as NotifyAccess=main wants.
cat >"$T/stub.py" <<'PY'
import os, socket, sys, time
mode, delay, count = sys.argv[1], float(sys.argv[2]), sys.argv[3]
n = int(open(count).read()) + 1 if os.path.exists(count) else 1
open(count, "w").write(str(n))
if mode == "crash" or (mode == "crash-once" and n == 1):
    sys.exit(1)
if mode == "hang":
    time.sleep(3600)
time.sleep(delay)
addr = os.environ["NOTIFY_SOCKET"]
s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
s.connect("\0" + addr[1:] if addr.startswith("@") else addr)
s.send(b"READY=1")
time.sleep(3600)
PY

# The shipped unit, as a system unit: ExecStart is the stub; the session's
# own lines (its target, its socket file, its slice) go; the timeout and the
# window are scaled; OnFailure= names the stand-in card.
unit() { # MODE DELAY
  sed -e "s#^ExecStart=.*#ExecStart=/usr/bin/python3 $T/stub.py $1 $2 $T/count#" \
    -e '/^\(PartOf\|After\|EnvironmentFile\|Slice\)=/d' \
    -e "s/^TimeoutStartSec=.*/TimeoutStartSec=$t_timeout/" \
    -e "s/^StartLimitIntervalSec=.*/StartLimitIntervalSec=$t_interval/" \
    -e "s/^RestartSec=.*/RestartSec=${t_rsec_ms}ms/" \
    -e "s/^OnFailure=.*/OnFailure=$SAFE/" "$U" >"/run/systemd/system/$SH"
  printf '[Service]\nType=oneshot\nExecStart=/bin/sh -c "date +%%s.%%N >>%s/card"\n' "$T" >"/run/systemd/system/$SAFE"
  systemctl stop "$SH" "$SAFE" 2>/dev/null || true
  systemctl reset-failed "$SH" "$SAFE" 2>/dev/null || true
  rm -f "$T/count" "$T/card"
  systemctl daemon-reload
}
starts() { cat "$T/count" 2>/dev/null || echo 0; }
cards() { [ -f "$T/card" ] && wc -l <"$T/card" || echo 0; }
state() { systemctl show -P ActiveState "$SH"; }
result() { systemctl show -P Result "$SH"; }
wait_for() { # SECONDS COMMAND...
  local end=$(($(date +%s) + $1)); shift
  until "$@"; do [ "$(date +%s)" -lt "$end" ] || return 1; sleep 0.2; done
}
is_active() { [ "$(state)" = active ]; }
is_failed() { [ "$(state)" = failed ]; }

# One failed start, then a good one: no card.
unit crash-once 0
systemctl start --no-block "$SH"
wait_for 20 is_active || fail "crash-once: the shell never came up (state $(state), starts $(starts))"
sleep 2
[ "$(cards)" = 0 ] || fail "crash-once: the card showed after one failed start that systemd retried"
echo "shell-restart: crash-once: $(starts) starts, state $(state) ($(result)), cards $(cards)"

# A slow start inside the (scaled) timeout: let through, no card.
unit good "$((t_timeout - 1)).5"
systemctl start --no-block "$SH"
wait_for $((t_timeout + 5)) is_active || fail "slow start: not active (state $(state), starts $(starts))"
[ "$(starts)" = 1 ] || fail "slow start: $(starts) starts, want 1"
[ "$(cards)" = 0 ] || fail "slow start: the card showed"
echo "shell-restart: slow start: $(starts) starts, state $(state) ($(result)), cards $(cards)"

# Always crashing: the card once, after the last start.
unit crash 0
systemctl start --no-block "$SH"
wait_for 30 is_failed || fail "crash: systemd never gave up (state $(state), starts $(starts))"
sleep 2
[ "$(starts)" = "$burst" ] || fail "crash: $(starts) starts, want $burst"
[ "$(cards)" = 1 ] || fail "crash: the card showed $(cards) times, want once"
echo "shell-restart: crash: $(starts) starts, state $(state) ($(result)), cards $(cards)"

# Never READY=1: the card once, after the last timeout (and not before).
unit hang 0
systemctl start --no-block "$SH"
wait_for $((burst * t_timeout - 1)) is_failed && fail "hang: systemd gave up before $burst timeouts"
[ "$(cards)" = 0 ] || fail "hang: the card showed before the last timeout"
wait_for $((t_interval + 10)) is_failed || fail "hang: systemd never gave up (state $(state), starts $(starts))"
sleep 2
[ "$(starts)" = "$burst" ] || fail "hang: $(starts) starts, want $burst"
[ "$(cards)" = 1 ] || fail "hang: the card showed $(cards) times, want once"
echo "shell-restart: hang: $(starts) starts, state $(state) ($(result)), cards $(cards)"

[ "$fails" = 0 ] || { echo "shell-restart: $fails failed" >&2; exit 1; }
echo "shell-restart: OK"
