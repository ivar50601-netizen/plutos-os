# shellcheck shell=bash
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016,SC2034
# Helpers for the lock-screen session tests (SP3 Task 10). Source after
# rig.sh and shell.sh, from the repository root. The lock is built with
# --features test-hooks (org.pikkoos.LockTest1, the fake monitor FIFO and
# PIKKO_LOCK_PAM_SERVICE), and PAM is the rig's `pikko-test` service, whose
# only secret is a passphrase generated per run (never committed).
#
# lock_build                 cargo build pikko-lock with test hooks; sets LOCK_BIN (fails if the build does)
# lock_rig_up [rig_up args]  rig_up, the logind mock, the hint set true (as the shell does)
# lock_passphrase [TEXT]     writes the run's passphrase file (random when no TEXT); sets PASSPHRASE
# lock_start [VAR=val…]      starts pikko-lock (log in $RIG_OUT/lock-N.log); sets LOCK_PID, LOCK_LOG
# lock_wait_covered          waits until State().covered
# lock_state                 State() JSON
# lock_json EXPR             a Python expression over the state `s`
# lock_atspi MODE            yes/no: focused (a password text node has focus) or insensitive
# hint_calls                 the mock logind's SetLockedHint lines

LOCK_BIN=""
LOCK_PID=""
LOCK_LOG=""
LOCK_N=0
LOGIND_CALLS=""
PASS_FILE=/etc/pikko-test/passphrase

lock_build() {
  shell_ui_ready || return 1
  # A failed build stops here: going on would start no locker, and the test
  # would report a lock that never covered the session.
  if ! cargo build -q --manifest-path desktop/Cargo.toml -p pikko-lock --features test-hooks; then
    echo "lock_build: pikko-lock did not build (see cargo's error above)" >&2
    return 1
  fi
  LOCK_BIN="$PWD/desktop/target/debug/pikko-lock"
}

lock_rig_up() {
  rig_up "$@"
  rig_mock_start_file desktop/docker/rig/logind_mock.py org.freedesktop.login1
  LOGIND_CALLS="$RIG_OUT/mock-logind.calls"
  # The shell sets the hint before it starts the lock (Task 12).
  gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1/session/_3 \
    -m org.freedesktop.login1.Session.SetLockedHint true >/dev/null
}

lock_passphrase() {
  PASSPHRASE="${1:-fx-$RANDOM$RANDOM}"
  printf '%s' "$PASSPHRASE" >"$PASS_FILE"
}

lock_start() {
  LOCK_N=$((LOCK_N + 1))
  LOCK_LOG="$RIG_OUT/lock-$LOCK_N.log"
  PIKKO_LOCK_PAM_SERVICE=pikko-test rig_spawn env "$@" "$LOCK_BIN" >"$LOCK_LOG" 2>&1
  LOCK_PID="$RIG_LAST_PID"
}

lock_state() {
  python3 - <<'PY'
import dbus

bus = dbus.SessionBus()
o = bus.get_object("org.pikkoos.Lock1", "/org/pikkoos/LockTest1")
print(dbus.Interface(o, "org.pikkoos.LockTest1").State())
PY
}

lock_json() {
  lock_state | python3 -c 'import json, sys; s = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"
}

lock_wait_covered() {
  if ! rig_wait '[ "$(lock_json "s[\"covered\"]")" = True ]' "${1:-60}"; then
    cat "$LOCK_LOG" >&2
    rig_assert_eq "not covered" "covered" "the lock covers the session"
  fi
}

lock_atspi() {
  python3 - "$1" <<'PY'
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

mode = sys.argv[1]
found = False


def walk(acc, depth=0):
    global found
    if depth > 64:
        return
    if acc.get_role_name() == "password text":
        states = acc.get_state_set()
        if mode == "focused" and states.contains(Atspi.StateType.FOCUSED):
            found = True
        if mode == "insensitive" and not states.contains(Atspi.StateType.SENSITIVE):
            found = True
    for i in range(acc.get_child_count()):
        child = acc.get_child_at_index(i)
        if child is not None:
            walk(child, depth + 1)


try:
    walk(Atspi.get_desktop(0))
except Exception as e:
    print(f"lock_atspi: {e}", file=sys.stderr)
print("yes" if found else "no")
PY
}

hint_calls() {
  grep 'CALL SetLockedHint' "$LOGIND_CALLS" 2>/dev/null || true
}

# lock_unlock_with_passphrase: types the run's passphrase and Enter.
lock_type_and_enter() {
  rig_type "$1"
  rig_key Return
}

# lock_wait_exit [SECONDS]: waits for the locker to exit (bounded), then
# returns its exit status. Fails the test with the lock's log when it stays.
lock_wait_exit() {
  if ! rig_wait '! kill -0 "$LOCK_PID" 2>/dev/null' "${1:-20}"; then
    cat "$LOCK_LOG" >&2
    rig_assert_eq "still running" "exited" "the locker exits"
  fi
  wait "$LOCK_PID"
}
