#!/usr/bin/env bash
# Session test: asking for alarms and timers on the home screen,
# with the real agentd
# (`--fake-system`: no model, no network) and the real pikko-ringer. Its sound is the rig's
# stand-ins.
# - A timer that is typed is a row with its name. It rings, on the card, and "stop" ends it.
# - "Cancel it" and "Turn off" switch an alarm off; neither deletes it.
# - "Change" starts Clock with `--alarm` and the alarm's number, and nothing else.
# - What nobody understands is answered with the ringer's own hint. Without a ringer, the answer
#   says that alarms aren't working.
# - A name is in nothing that agentd keeps or logs.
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
cargo build -q --manifest-path core/Cargo.toml --locked -p agentd
cargo build -q --manifest-path desktop/Cargo.toml --locked -p rig-probe --bin rig-click
CLICK="$PWD/desktop/target/debug/rig-click"

rig_up
export XDG_DATA_HOME="$RIG_RUNTIME/data"
mkdir -p "$XDG_DATA_HOME/applications"
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*

# Clock, as it is installed, with a program that notes how it was started.
OPENED="$RIG_RUNTIME/opened"
printf '#!/bin/sh\necho "$*" >>"%s"\n' "$OPENED" >"$RIG_RUNTIME/clock"
chmod +x "$RIG_RUNTIME/clock"
cat >"$XDG_DATA_HOME/applications/org.pikkoos.Clock.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Clock
Exec=$RIG_RUNTIME/clock clock
EOF
# systemd starts it, on the apps' socket.
rig_mock_systemd
ln -s "$(rig_real_display)" "$RIG_RUNTIME/wayland-1"
rig_mock_systemd_units
gdbus call --session -d org.freedesktop.systemd1 -o /org/freedesktop/systemd1 \
  -m org.freedesktop.DBus.Mock.AddProperty org.freedesktop.systemd1.Manager \
  Environment "<['HOME=$HOME', 'WAYLAND_DISPLAY=wayland-1']>" >/dev/null

ringer_start
rig_spawn "$PWD/core/target/debug/agentd" --fake-system --ringer >"$RIG_OUT/agentd.log" 2>&1
PIKKO_TEST_NO_HOME=0 PIKKO_TEST_NO_MENUBAR=0 shell_start
rig_wait '[ "$(shell_json "s[\"indicator\"]")" = "AI on device" ]' 20 ||
  rig_assert_eq "$(shell_json 's["indicator"]')" "AI on device" "agentd is up"

# What the shell's own accessibility tree says, as "role:name" and "role:text" lines.
shell_names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and "pikko" in n["name"].lower())
    if inside:
        yield from (n["role"] + ":" + n[k] for k in ("name", "text") if n[k])
    for c in n.get("children", []):
        yield from walk(c, inside)

print("\n".join(walk(json.load(sys.stdin), False)))'
}
says() { shell_names | grep -F -- "$1" >/dev/null; }
# What went before, for a test that failed. The rig keeps only the last test's logs.
logs() {
  tail -n 20 "$RIG_OUT/shell.log" >&2 || true
  tail -n 20 "$RIG_OUT/agentd.log" >&2 || true
  cp "$RIG_OUT/agentd.log" "$RIG_OUT/ask-clock-agentd.log" || true
}
expect() { # TEXT WHAT
  rig_wait "says $(printf %q "$1")" 20 || {
    logs
    shell_names >&2 || true
    rig_shot ask-clock-failed || true
    rig_assert_eq "not there" "$1" "$2"
  }
}
expect_gone() { # TEXT WHAT
  rig_wait "! says $(printf %q "$1")" 20 || rig_assert_eq "still there" "no $1" "$2"
}
# The line where one types: "focused" or "not", a bar, and what is in it. "none|" without one.
composer() {
  python3 - <<'PY'
import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def text_of(acc):
    try:
        t = acc.get_text_iface()
        return Atspi.Text.get_text(t, 0, Atspi.Text.get_character_count(t)) if t else ""
    except GLib.Error:
        return ""


def walk(acc, inside, depth=0):
    if depth > 64:
        return
    name = acc.get_name() or ""
    inside = inside or (acc.get_role_name() == "application" and "pikko" in name.lower())
    states = acc.get_state_set()
    if inside and name.startswith("Ask ") and states.contains(Atspi.StateType.EDITABLE):
        focused = states.contains(Atspi.StateType.FOCUSED)
        yield ("focused" if focused else "not") + "|" + text_of(acc)
    for i in range(acc.get_child_count()):
        child = acc.get_child_at_index(i)
        if child is not None:
            yield from walk(child, inside, depth + 1)


try:
    found = next(walk(Atspi.get_desktop(0), False), "none|")
except Exception as e:  # the tree changed meanwhile
    found = f"none|{e}"
print(found)
PY
}
# Typed on the home. A click beside its jobs gives it the keyboard, and "/" goes to the line where
# one types. Nothing is typed before that line has the keyboard, and nothing is sent that isn't
# what was typed.
ask() {
  "$CLICK" 6 450
  rig_wait '[[ "$(composer)" == focused\|* ]] || { rig_key slash; sleep 0.4; false; }' 10 ||
    rig_assert_eq "$(composer)" "focused|" "the line where one types has the keyboard"
  rig_key ctrl+a
  rig_key BackSpace
  rig_type "$1"
  rig_wait "[ \"\$(composer)\" = $(printf %q "focused|$1") ]" 10 ||
    rig_assert_eq "$(composer)" "focused|$1" "what was typed is in the line"
  rig_key Return
}
alarms() { ringer State | json '[(a["time"], a["when"], a["on"]) for a in v["alarms"]]'; }
expect_alarms() { # LIST WHAT
  rig_wait "[ \"\$(alarms)\" = $(printf %q "$1") ]" 10 || rig_assert_eq "$(alarms)" "$1" "$2"
}

expect "Ask Plutos" "the home is there"

# ------------------------------------------------------------- a timer
ask "set a timer for 5 seconds for Biryani"
expect "5 second timer" "the timer is a row"
expect "Change 5 second timer" "with its buttons"
expect "Biryani. Press Super and P to answer." "it rings, on the card"
rig_assert_eq "$(ringing)" 1 "it rings"
ask "stop"
expect "Stopped the 5 second timer." "what was stopped is said"
rig_assert_eq "$(ringing)" 0 "nothing rings any more"

# ------------------------------------------------------------- an alarm
ask "wake me at 7 every weekday"
expect "7:00, Weekdays" "the alarm is a row"
expect "Next alarm in " "with the ringer's words"
expect_alarms "[('7:00', 'Weekdays', True)]" "the ringer has it"
ask "cancel it"
expect "The 7:00 alarm is off." "cancel it"
expect_alarms "[('7:00', 'Weekdays', False)]" "it is off, and still there"

ask "wake me at 6:30 every weekday"
expect "Turn off 6:30, Weekdays, Wake up" "another one"
atspi_press "Turn off 6:30, Weekdays, Wake up"
expect_alarms "[('6:30', 'Weekdays', False), ('7:00', 'Weekdays', False)]" "Turn off"
expect_gone "Turn off 6:30, Weekdays" "the button went with it"

tell SetAlarm '{"hour":8,"minute":30,"days":96,"name":"Biryani"}'
ask "what alarms do I have?"
expect "8:30, Saturday and Sunday" "the list, with one that was set in Clock"
rig_shot ask-clock

# ------------------------------------------------------------- not understood
hint="$(ringer Read "wake me every other monday at 7")"
[[ "$hint" == error:* ]] || rig_assert_eq "$hint" "a hint" "the ringer doesn't know every other Monday"
ask "wake me every other monday at 7"
expect "${hint#error: }" "the ringer's hint, as there is nobody else to ask"

# ------------------------------------------------------------- Change
atspi_press "Change 6:30, Weekdays, Wake up"
id="$(ringer State | json 'v["alarms"][0]["id"]')"
rig_wait '[ -s "$OPENED" ]' 10 || {
  logs
  rig_assert_eq "not started" "started" "Change starts Clock"
}
rig_assert_eq "$(cat "$OPENED")" "clock --alarm $id" "at that alarm"
sleep 1
rig_shot ask-clock-panel

# ------------------------------------------------------------- no ringer
ringer_end TERM
reply="$(shell_call_as home '{"id":1,"body":{"call":"home_ask","args":{"text":"set a timer for 1 minute"}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "the question is answered"
expect "Alarms aren't working right now." "what is wrong is said"

kept="$(grep -rl Biryani "$RIG_RUNTIME/pikko" "$RIG_OUT/agentd.log" || true)"
rig_assert_eq "$kept" "" "agentd keeps no name"
echo "ask_clock ok"
