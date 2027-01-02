#!/usr/bin/env bash
# Session test: pikko-lock's windows, takeover and hint (SP3 Task 10).
#   desktop/docker/rig-run.sh desktop/docker/session-tests/run.sh t_lock
# Needs the prebuilt UI (desktop/docker/ui-run.sh npm run build). The
# passphrase is generated per run and never stored in the repository. The
# hotplug checks come last: when no route plugs an output while locked
# (RIG_HOTPLUG_LOCKED=none), they print SKIP and stop.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -uo pipefail
cd "$(dirname "$0")/../../.." || exit 2
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lock.sh
. desktop/docker/session-tests/lock.sh
trap rig_down EXIT

INK="#0E1116"

# --- the shipped unit and PAM file (checked as written, the binary swapped for one that exists)
UNIT_DIR="$(mktemp -d)"
sed 's|^ExecStart=.*|ExecStart=/bin/true|' desktop/lock/data/pikko-lock.service >"$UNIT_DIR/pikko-lock.service"
cp desktop/lock/data/pikko-lock-fallback.service "$UNIT_DIR/"
grep -qx 'ExecStart=/usr/libexec/pikko/pikko-lock' desktop/lock/data/pikko-lock.service ||
  rig_assert_eq "other" "ExecStart=/usr/libexec/pikko/pikko-lock" "the unit starts the locker"
for line in Type=simple EnvironmentFile=%t/pikko/trusted.env Restart=on-failure RestartSec=0.2 RestartSteps=5 RestartMaxDelaySec=5 StartLimitIntervalSec=120 StartLimitBurst=6 OnFailure=pikko-lock-fallback.service; do
  grep -qxF "$line" desktop/lock/data/pikko-lock.service || rig_assert_eq "missing" "$line" "the unit has $line"
done
if grep -q '^\[Install\]' desktop/lock/data/pikko-lock.service; then
  rig_assert_eq "has [Install]" "no WantedBy" "the shell starts the lock, not the target"
fi
mkdir -m 700 "$UNIT_DIR/run"
if ! out="$(cd "$UNIT_DIR" \
  && XDG_RUNTIME_DIR="$UNIT_DIR/run" systemd-analyze verify --user pikko-lock.service 2>&1)"; then
  echo "$out" >&2
  rig_assert_eq "failed" "verified" "systemd-analyze verify --user pikko-lock.service"
fi
rm -rf "$UNIT_DIR"
rig_assert_eq "$(tr -d '\n' <desktop/lock/data/pam.d/pikko-lock | grep -c '@include common-auth@include common-account')" 1 "the PAM file includes common-auth and common-account"

lock_build || exit 1
lock_passphrase
rm -f /etc/pikko-test/slow

ink_on() { # NAME OUTPUT [X Y]: a fresh shot of OUTPUT, then that pixel is ink
  rig_shot_output "$1" "$2" && [ "$(rig_pixel "$1" "${3:-5}" "${4:-5}")" = "$INK" ]
}

outputs_are() { # PYTHON-LIST: the sorted outputs State() reports
  [ "$(lock_json 'sorted(s["outputs"])')" = "$1" ]
}

wait_ink() { # NAME OUTPUT SECONDS
  if ! rig_wait "ink_on $1 $2" "$3"; then
    for p in "0 0" "2 2" "5 5" "10 10" "30 30" "100 100"; do
      # shellcheck disable=SC2086
      echo "pixel $2 $p: $(rig_pixel "$1" $p)" >&2
    done
    rig_assert_eq "$(rig_pixel "$1" 5 5)" "$INK" "$2 shows ink at (5,5)"
  fi
}

# --- locks_every_output_and_covers_with_ink
lock_rig_up --outputs 2
lock_start
lock_wait_covered
wait_ink two1 HEADLESS-1 10
wait_ink two2 HEADLESS-2 10
rig_assert_eq "$(lock_json 'sorted(s["outputs"])')" "['HEADLESS-1', 'HEADLESS-2']" "State().outputs has both outputs"
rig_assert_eq "$(lock_json 's["web_process_count"] <= 1')" True "one shared web process"
kill "$LOCK_PID"
rig_down

# --- fake monitors (always run): add gets a window at once; remove keeps a focusable field
lock_rig_up
FIFO="$RIG_OUT/fake-monitors"
rm -f "$FIFO"
mkfifo "$FIFO"
lock_start PIKKO_LOCK_FAKE_MONITORS="$FIFO"
lock_wait_covered
rig_assert_eq "$(lock_json 'sorted(s["outputs"])')" "['HEADLESS-1']" "one real output to begin with"
(echo "add FAKE-1" >"$FIFO") &
if ! rig_wait "outputs_are \"['FAKE-1', 'HEADLESS-1']\"" 1; then
  rig_assert_eq "$(lock_json 'sorted(s["outputs"])')" "['FAKE-1', 'HEADLESS-1']" "fake_monitor_add_gets_a_window_at_once"
fi
(echo "remove FAKE-1" >"$FIFO") &
if ! rig_wait "outputs_are \"['HEADLESS-1']\"" 1; then
  rig_assert_eq "$(lock_json 's["outputs"]')" "['HEADLESS-1']" "the fake output goes"
fi
rig_assert_eq "$(lock_atspi focused)" yes "fake_monitor_remove_keeps_a_focusable_password_field"
rig_down

# --- lock_since: written once, survives a restart, replaced when another session's
lock_rig_up
SINCE="$XDG_STATE_HOME/pikko/lock-since"
mkdir -p "$XDG_STATE_HOME/pikko"
printf '9\n2026-01-01T00:00:00\n' >"$SINCE"
lock_start
lock_wait_covered
rig_wait '[ "$(head -n1 "$SINCE")" = 3 ]' 10
rig_assert_eq "$(head -n1 "$SINCE")" 3 "lock_since_of_another_session_is_replaced"
FIRST="$(cat "$SINCE")"
kill -9 "$LOCK_PID"
wait "$LOCK_PID" 2>/dev/null
sleep 2
lock_start
lock_wait_covered
sleep 1
rig_assert_eq "$(cat "$SINCE")" "$FIRST" "lock_since_written_once_and_survives_locker_restart"
rig_down

# --- killed_locker_leaves_screen_covered_and_next_locker_takes_over
# labwc paints an abandoned lock black (Task 1): the proof is that the screen
# stays ink or black, never anything else, and the next locker is covered.
lock_rig_up
lock_start
lock_wait_covered
wait_ink kill0 HEADLESS-1 10
kill -9 "$LOCK_PID"
wait "$LOCK_PID" 2>/dev/null
sleep 1
rig_shot_output killed HEADLESS-1
case "$(rig_pixel killed 100 100)" in
  "$INK" | "#000000") ;;
  *) rig_assert_eq "$(rig_pixel killed 100 100)" "ink or black" "the killed locker leaves the screen covered" ;;
esac
lock_start
lock_wait_covered
wait_ink kill1 HEADLESS-1 10
lock_type_and_enter "x"
if ! rig_wait '[ "$(lock_json "s[\"pam_attempts\"]")" = 1 ]' 20; then
  cat "$LOCK_LOG" >&2
  rig_assert_eq "$(lock_json 's["pam_attempts"]')" 1 "typing works after the takeover"
fi
rig_down

# --- lock_failure_exits_2_and_never_clears_hint (a second locker while one is live)
lock_rig_up
lock_start
lock_wait_covered
"$LOCK_BIN" >"$RIG_OUT/lock-second.log" 2>&1 &
SECOND=$!
wait "$SECOND"
rig_assert_eq "$?" 2 "lock_failure_exits_2: the second locker exits 2"
rig_assert_eq "$(hint_calls | grep -c ' false')" 0 "the mock logind recorded no SetLockedHint(false)"
rig_assert_eq "$(lock_json 's["covered"]')" True "the first locker still covers"
rig_down

# --- correct passphrase: hint goes to session _3, then unlock, exit 0, lock-since gone
lock_rig_up
SINCE="$XDG_STATE_HOME/pikko/lock-since"
lock_start
lock_wait_covered
rig_wait '[ -f "$SINCE" ]' 10
rig_assert_eq "$(hint_calls | grep -c 'session/self')" 0 "no call on session/self"
lock_type_and_enter "$PASSPHRASE"
lock_wait_exit
rig_assert_eq "$?" 0 "correct_passphrase_unlocks_clears_hint_and_exits_0: exit 0"
if ! hint_calls | tail -n1 | grep -q '/session/_3 false'; then
  hint_calls >&2
  rig_assert_eq "no hint" "SetLockedHint(false) on session/_3" "hint_goes_to_the_session_in_xdg_session_id"
fi
[ ! -e "$SINCE" ] || rig_assert_eq "present" "removed" "lock_since_removed_after_unlock"
rig_shot_output after HEADLESS-1
[ "$(rig_pixel after 5 5)" != "$INK" ] || rig_assert_eq "$INK" "not ink" "the pixel is no longer ink after unlock"
rig_down

# --- the hotplug checks (skipped when no route exists); they exit the script
lock_rig_up --outputs 2
lock_start
lock_wait_covered
rig_require_hotplug_locked
rig_output_add HEADLESS-3 || rig_assert_eq "stayed" "plugged" "HEADLESS-3 plugs while locked"
# Covered at once: every shot of the new output, from the first, is the lock's
# ink or labwc's black (the compositor blanks an output that has no lock
# surface yet), never anything else. The lock's own window then draws there:
# within a second on an idle machine, later on a loaded one (seen once in 60
# rounds with three rigs and two busy loops at once), hence the 10 s.
covered_shot() { # NAME OUTPUT: a fresh shot; fails the test if it shows the session
  local px
  rig_shot_output "$1" "$2" || return 1
  px="$(rig_pixel "$1" 5 5)"
  case "$px" in
    "$INK") return 0 ;;
    "#000000") return 1 ;;
    *) rig_assert_eq "$px" "ink or black" "output_added_while_locked_is_covered_at_once ($2 showed something else)" ;;
  esac
}
deadline=$(($(rig_uptime) + 10))
until covered_shot hot3 HEADLESS-3; do
  [ "$(rig_uptime)" -lt "$deadline" ] || rig_assert_eq "$(rig_pixel hot3 5 5)" "$INK" "the lock window draws on an output added while locked"
  sleep 0.1
done
for gone in HEADLESS-1 HEADLESS-3; do
  rig_output_remove "$gone" || rig_assert_eq "stayed" "removed" "$gone unplugs while locked"
  if ! rig_wait '[ "$(lock_atspi focused)" = yes ]' 2; then
    rig_assert_eq "$(lock_atspi focused)" yes "unplug_focused_output_keeps_a_password_field_focused (after $gone)"
  fi
done
echo "LOCK TEST OK"
