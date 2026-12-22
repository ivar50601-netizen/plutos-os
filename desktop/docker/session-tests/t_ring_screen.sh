#!/usr/bin/env bash
# Session test: what rings, and a screen that is off or a computer about to sleep,
# with the real pikko-ringer. The test plays
# systemd, logind and the lock screen.
# - A ring turns the screens on. When a lock was due, they stay dark until it covers them, so
#   nobody sees the desktop of a computer that would have been locked.
# - They go off again by themselves. Once it is locked the next ring turns them on at once.
# - While the lock doesn't come they stay dark, until a key turns them on as ever. Without a
#   password there is no lock to wait for.
# - Plugged in, a computer with an alarm on doesn't put itself to sleep, also when the ringer is
#   slow to say so. On battery it does, unless something is due within the hour.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../rig/ringer.sh
. desktop/docker/rig/ringer.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
trap rig_down EXIT

shell_build
ringer_build
rig_up
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*
rig_mock_start_file desktop/docker/rig/logind_mock.py org.freedesktop.login1
LOGIND_CALLS="$RIG_OUT/mock-logind.calls"
rig_mock_systemd
laptop_start

# The lock screen as systemd reports it (it runs once the shell started it), and as it reports itself.
LOCK_UNIT_PATH=/org/freedesktop/systemd1/unit/pikko_2dlock_2eservice
python3 - "$LOCK_UNIT_PATH" <<'PY'
import sys

import dbus

path = sys.argv[1]
mock = dbus.Interface(dbus.SessionBus().get_object("org.freedesktop.systemd1", "/org/freedesktop/systemd1"),
                      "org.freedesktop.DBus.Mock")
mock.AddMethod("org.freedesktop.systemd1.Manager", "GetUnit", "s", "o", f"ret = '{path}'")
mock.AddObject(path, "org.freedesktop.systemd1.Unit",
               dbus.Dictionary({"ActiveState": dbus.String("inactive")}, signature="sv"),
               dbus.Array([], signature="(ssss)"))
PY
rig_spawn python3 -m dbusmock --session org.pikkoos.Lock1 /org/pikkoos/Lock1 org.pikkoos.Lock1 \
  >"$RIG_OUT/mock-lock1.log" 2>&1
rig_wait 'rig_bus_has session org.pikkoos.Lock1' 10
gdbus call --session -d org.pikkoos.Lock1 -o /org/pikkoos/Lock1 \
  -m org.freedesktop.DBus.Mock.AddProperty org.pikkoos.Lock1 Covered "<false>" >/dev/null

unit_is() { # active | inactive
  gdbus call --session -d org.freedesktop.systemd1 -o "$LOCK_UNIT_PATH" \
    -m org.freedesktop.DBus.Properties.Set org.freedesktop.systemd1.Unit ActiveState "<'$1'>" >/dev/null
}
covered() { # true | false
  gdbus call --session -d org.pikkoos.Lock1 -o /org/pikkoos/Lock1 \
    -m org.freedesktop.DBus.Properties.Set org.pikkoos.Lock1 Covered "<$1>" >/dev/null
}
unlock() { # what pikko-lock does after the password
  gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1/session/_3 \
    -m org.freedesktop.login1.Session.SetLockedHint false >/dev/null
  covered false
  unit_is inactive
}
locks() { grep -c 'StartUnit "pikko-lock.service" "replace"' "$RIG_SYSTEMD_CALLS" || true; }
sleeps() { grep -c 'CALL Suspend' "$LOGIND_CALLS" 2>/dev/null || true; }
# A screen that is off can't be photographed.
lit() { timeout 3 grim "$RIG_OUT/lit.png" 2>/dev/null; }
said_dark() { [ "$(shell_json 's["idle"]')" = screen_off ]; }
expect_dark() { # SECONDS WHAT
  rig_wait 'said_dark && ! lit' "$1" || {
    tail -20 "$RIG_OUT/shell.log" >&2
    rig_assert_eq "lit, $(shell_json 's["idle"]')" "dark" "$2"
  }
}
stop_all() {
  while [ "$(ringing)" != 0 ]; do tell Answer "$(ring_id)" stop; done
}
sleep_after() { # MINUTES on both, 0 for never
  gsettings set org.pikkoos.power sleep-ac-minutes "$1"
  gsettings set org.pikkoos.power sleep-battery-minutes "$1"
}

# What `passwd -S` says about this account, for the shell.
password() { # P (there is one) | NP
  echo "ubuntu $1 2026-12-17 0 99999 7 -1" >"$RIG_RUNTIME/password"
}
password P
mkdir "$RIG_RUNTIME/bin"
printf '#!/bin/sh\ncat "%s"\n' "$RIG_RUNTIME/password" >"$RIG_RUNTIME/bin/passwd"
chmod +x "$RIG_RUNTIME/bin/passwd"
export PATH="$RIG_RUNTIME/bin:$PATH"

sleep_after 0
ringer_start
# Dark after 4 s without input, and the lock 30 s later. Asleep after 5 s, once that is on.
PIKKO_IDLE_TEST=4,30 PIKKO_SLEEP_TEST_S=5 shell_start
rig_spawn python3 desktop/docker/rig/testapp.py --fullscreen --record "$RIG_OUT/typed.txt" "A letter" \
  >"$RIG_OUT/testapp.log" 2>&1
rig_wait 'rig_shot open && [ "$(rig_pixel open 100 2)" = "#13579B" ]' 20 ||
  rig_assert_eq "$(rig_pixel open 100 2)" "#13579B" "a window over the whole screen"

# ------------------------------------------------- dark, and a lock is due
rig_key Escape
expect_dark 15 "nobody touches the computer"
rig_assert_eq "$(locks)" 0 "the lock is still to come"
tell StartTimer 1 Rice
rig_wait '[ "$(locks)" = 1 ]' 6 || rig_assert_eq "$(locks)" 1 "a ring asks for the lock"
unit_is active
sleep 1.5
! lit || rig_assert_eq "the screen is on" "dark until the lock covers it" "nobody sees the open desktop"
covered true
rig_wait lit 2 || rig_assert_eq "dark" "lit" "the screen comes on with the lock"
rig_assert_eq "$(ringing)" 1 "it rings"

expect_dark 15 "it goes off again by itself"
tell StartTimer 1 Egg
rig_wait lit 4 || rig_assert_eq "dark" "lit" "locked, it comes on at once for the next one"
rig_assert_eq "$(locks)" 1 "it was locked already"

# ------------------------------------------------- a lock that never comes
stop_all
unlock
rig_key Escape
rig_wait lit 5 || rig_assert_eq "dark" "lit" "a key turns the screen on"
expect_dark 15 "nobody touches the computer again"
asked="$(locks)"
tell StartTimer 1 Rice
rig_wait '[ "$(locks)" -gt "$asked" ]' 6 || rig_assert_eq "$(locks)" "more than $asked" "another ring asks for the lock"
sleep 6
! lit || rig_assert_eq "the screen is on" "dark" "a slow lock: nobody sees the open desktop"
rig_key Escape
rig_wait lit 5 || rig_assert_eq "dark" "lit" "a key turns the screen on, as ever"
tell Answer "$(ring_id)" stop
unlock

# ------------------------------------------------- no password, so nothing to lock
password NP
expect_dark 15 "nobody touches the computer"
asked="$(locks)"
tell StartTimer 1 Rice
rig_wait lit 4 || rig_assert_eq "dark" "lit" "without a password the screen comes on at once"
rig_assert_eq "$(locks)" "$asked" "and nothing is locked"
tell Answer "$(ring_id)" stop

# ------------------------------------------------- asleep or awake
sleep_after 30
asleep_soon() { # WHAT: a key, then nobody touches it
  local before
  before="$(sleeps)"
  rig_key Escape
  rig_wait "[ \"\$(sleeps)\" -gt $before ]" 15 || rig_assert_eq "awake" "asleep" "$1"
}
stays_awake() { # WHAT
  local before
  before="$(sleeps)"
  rig_key Escape
  sleep 10
  rig_assert_eq "$(($(sleeps) - before)) times" "0 times" "$1"
}
asleep_soon "with no alarm on, it sleeps as ever"
read -r hour minute < <(date -d '+3 hours' '+%-H %-M')
tell SetAlarm "{\"hour\":$hour,\"minute\":$minute,\"days\":0}"
stays_awake "plugged in, it stays awake for the alarm"
kill -STOP "$RINGER_PID"
stays_awake "an answer that doesn't come isn't a no"
kill -CONT "$RINGER_PID"
laptop_set OnBattery true
sleep 1
asleep_soon "on battery it doesn't, for an alarm in three hours"
tell StartTimer 600 Cake
stays_awake "but it does for a timer of ten minutes"
tell StopTimer "$(ringer State | json 'v["timers"][0]["id"]')"
asleep_soon "and sleeps once that is stopped"
echo "ring_screen ok"
