# shellcheck shell=bash
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# Helpers for tests with the real pikko-ringer (alarms and timers), whose sound is the rig's
# stand-ins for pw-play, wpctl and pw-dump (rig/audio). Source after rig.sh, from the repository root.
#
#   ringer_build         cargo build pikko-ringer with test hooks
#   ringer_start         start it (after rig_up); RINGER_PID is set
#   ringer_end SIGNAL    end it with SIGNAL and wait for it
#   ringer METHOD [ARG…] call org.pikkoos.Ringer1 and print the answer, or "error: TEXT". A number
#                        goes as a number, true and false as such, 3,4 as a list of numbers, and
#                        everything else as text
#   tell METHOD [ARG…]   the same, where an error fails the test
#   json EXPR            a Python expression over v, the JSON on standard input
#   ringing              how many ring
#   ring_id              the id of the first one
#   missed               the sentences about those that were missed
#   laptop_start         a UPower stand-in: a laptop, plugged in, 82% charged, its lid open
#   laptop_set PROPERTY true|false

RINGER_BIN=""
RINGER_PID=""
RINGER_LOG=""

ringer_build() {
  if ! cargo build -q --manifest-path desktop/Cargo.toml --locked -p pikko-ringer --features test-hooks; then
    echo "ringer_build: pikko-ringer did not build (see cargo's error above)" >&2
    return 1
  fi
  RINGER_BIN="$PWD/desktop/target/debug/pikko-ringer"
}

ringer_start() {
  export PIKKO_TEST_AUDIO_BIN="$PWD/desktop/docker/rig/audio"
  export XDG_DATA_HOME="${XDG_DATA_HOME:-$RIG_RUNTIME/data}"
  RINGER_LOG="$RIG_OUT/ringer.log"
  rig_spawn "$RINGER_BIN" >>"$RINGER_LOG" 2>&1
  RINGER_PID="$RIG_LAST_PID"
  rig_wait 'rig_bus_has session org.pikkoos.Ringer1' 10 || {
    cat "$RINGER_LOG"
    rig_assert_eq "no answer" "a ringer" "pikko-ringer starts"
  }
}

ringer_end() {
  kill "-$1" "$RINGER_PID"
  wait "$RINGER_PID" 2>/dev/null || true
}

ringer() {
  python3 - "$@" <<'PY'
import re
import sys

import dbus


def arg(a):
    if a in ("true", "false"):
        return dbus.Boolean(a == "true")
    if re.fullmatch(r"\d+(,\d+)+", a):
        return dbus.Array([dbus.UInt32(n) for n in a.split(",")], signature="u")
    return dbus.UInt32(a) if a.isdigit() else a


bus = dbus.SessionBus()
try:
    obj = bus.get_object("org.pikkoos.Ringer1", "/org/pikkoos/Ringer1", introspect=False)
    method = obj.get_dbus_method(sys.argv[1], "org.pikkoos.Ringer1")
    said = method(*map(arg, sys.argv[2:]), timeout=5)
    print("" if said is None else said)
except dbus.DBusException as e:
    print("error:", e.get_dbus_message())
PY
}

tell() {
  local said
  said="$(ringer "$@")"
  [[ "$said" != error:* ]] || rig_assert_eq "$said" "no error" "$1"
}

json() { python3 -c 'import json, sys; v = json.load(sys.stdin); print(eval(sys.argv[1]))' "$1"; }
ringing() { ringer Ringing | json 'len(v["rings"])'; }
ring_id() { ringer Ringing | json 'v["rings"][0]["id"]'; }
missed() { ringer Ringing | json '[m["text"] for m in v["missed"]]'; }

laptop_start() {
  rig_mock_start upower
  python3 - <<'PY'
import dbus

up = dbus.SystemBus().get_object("org.freedesktop.UPower", "/org/freedesktop/UPower")
dbus.Interface(up, "org.freedesktop.DBus.Mock").SetupDisplayDevice(
    dbus.UInt32(2), dbus.UInt32(2), dbus.Double(82.0), dbus.Double(41.0), dbus.Double(50.0),
    dbus.Double(5.0), dbus.Int64(3600), dbus.Int64(0), True, "battery-good-symbolic", dbus.UInt32(1),
)
PY
  laptop_set OnBattery false
  laptop_set LidIsPresent true
}

laptop_set() {
  python3 - "$@" <<'PY'
import sys

import dbus

up = dbus.SystemBus().get_object("org.freedesktop.UPower", "/org/freedesktop/UPower")
change = {sys.argv[1]: dbus.Boolean(sys.argv[2] == "true", variant_level=1)}
dbus.Interface(up, "org.freedesktop.DBus.Mock").UpdateProperties("org.freedesktop.UPower", change)
PY
}
