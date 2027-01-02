#!/usr/bin/env bash
# App test: Clock, its own page, the real backend and the real pikko-ringer, with the shell's card.
# The sound is the rig's stand-ins.
# - "10 seconds for rice" and Enter: the timer is in the window and in the ringer.
# - With the window closed it rings, on the shell's card, with its name.
# - The stopwatch went on while the window was closed, and what was set elsewhere is there.
# - `pikko-app clock --alarm ID` opens that alarm in the window that is open.
# - A ringer that dies is said, with Try again, and the window goes on by itself when it is back.
# - A name with markup in it is shown as it was typed.
# - Clock may only make its own calls, and atspi_check finds nothing without a name.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../../.."
# shellcheck source=../../../docker/rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../../../docker/rig/ringer.sh
. desktop/docker/rig/ringer.sh
# shellcheck source=../../../docker/session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../../../docker/app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/clock/index.html" ]; then
  echo "t_clock: the UI build has no Clock page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
ringer_build
app_build

# labwc with the shipped rules: the one for Clock's own top among them.
LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R desktop/session/data/labwc/. "$LABWC_DIR/"
rig_up --labwc-config "$LABWC_DIR"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*
ringer_start
shell_start

# "role:name" and "role:text" of every node of the programs whose name begins with $1.
says() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and n["name"].startswith(sys.argv[1]))
    if inside:
        yield from (n["role"] + ":" + n[k] for k in ("name", "text") if n[k])
    for c in n.get("children", []):
        yield from walk(c, inside)

print("\n".join(walk(json.load(sys.stdin), False)))' "$1"
}
clock_says() { says pikko-app | grep -qF -- "$1"; }
expect() { # TEXT WHAT [SECONDS]
  rig_wait "clock_says $(printf %q "$1")" "${3:-15}" || {
    tail -20 "$RIG_OUT/app-clock.log" >&2
    says pikko-app >&2 || true
    rig_shot clock-failed || true
    rig_assert_eq "not there" "$1" "$2"
  }
}
expect_gone() { # TEXT WHAT
  rig_wait "! clock_says $(printf %q "$1")" 15 || rig_assert_eq "still there" "no $1" "$2"
}
has_keyboard() {
  [ "$(shell_json '[t["activated"] for t in s["toplevels"] if t["app_id"] == "org.pikkoos.Clock"]')" = "[True]" ]
}
clock_opens() { # WHAT
  APP_PAGE="" app_start clock
  expect "${2:-No alarm is on.}" "$1" 60
  rig_wait 'has_keyboard' 30 || rig_assert_eq "$(shell_json 's["toplevels"]')" "Clock, activated" "$1"
}
call() { app_call_as clock "{\"id\":9,\"body\":$1}"; }
ok() { # CALL WHAT
  local reply
  reply="$(call "$1")"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" None "$2"
}
timers() { ringer State | json '[(t["name"], t["label"]) for t in v["timers"]]'; }
clock_closes() {
  rig_key alt+F4
  rig_wait '! kill -0 "$APP_PID" 2>/dev/null' 10 || rig_assert_eq "running" "gone" "Alt+F4 closes Clock"
}

# ------------------------------------------------------------- a typed sentence
clock_opens "Clock opens with nothing set"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
rig_shot clock-empty
# The line at the bottom has the keyboard when Clock opens. The first key may
# be lost while the window takes it, so it is typed until it shows.
rig_wait 'rig_type 1; sleep 0.5; clock_says "entry:1"' 30 || {
  says pikko-app >&2 || true
  rig_assert_eq "no 1" "1" "typing reaches the line"
}
rig_key ctrl+a
rig_type "8 or 9"
rig_key Return
expect "I didn't get that" "a sentence that isn't clear"
clock_says "entry:8 or 9" || rig_assert_eq "$(says pikko-app)" "8 or 9" "what was typed stays"
rig_assert_eq "$(timers)" "[]" "and nothing is set"
rig_key ctrl+a
rig_type "20 seconds for <b>rice</b>"
rig_key Return
expect "<b>rice</b>" "the timer is in the window, its name as it was typed"
expect "Ready at " "when it is ready"
rig_assert_eq "$(timers)" "[('<b>rice</b>', '20 second timer')]" "and in the ringer"
rig_shot clock-timer

# ------------------------------------------------------------- the stopwatch, and closing
ok '{"call":"clock_stopwatch","args":{"press":"start"}}' "the stopwatch starts"
sleep 2
clock_closes

# ------------------------------------------------------------- it rings without a window
ring_windows() { shell_json 'sum(x["kind"] == "ringing" and x["visible"] for x in s["surfaces"])'; }
rig_wait '[ "$(ring_windows)" = 1 ] && says pikko-shell | grep -qF "<b>rice</b>"' 30 || {
  cat "$RINGER_LOG" >&2
  rig_assert_eq "$(ring_windows) card(s)" "a card with its name" "it rings with the window closed"
}
tell Answer "$(ring_id)" stop
rig_wait '[ "$(ring_windows)" = 0 ]' 10 || rig_assert_eq "$(ring_windows)" 0 "Stop"

# ------------------------------------------------------------- open again
ALARM="$(ringer SetAlarm '{"hour":7,"minute":0,"days":127,"name":"Wake up"}')"
clock_opens "open again" "Next alarm in "
expect "Wake up" "an alarm that was set elsewhere is there"
view() { json_get "$(call '{"call":"clock_state"}')" "j[\"ok\"]$1"; }
rig_assert_eq "$(view '["stopwatch"]["runs"], j["ok"]["stopwatch"]["elapsed_ms"] > 15000')" "(True, True)" "the stopwatch went on while Clock was closed"

# `--alarm ID` on an open window: its editor, in the same process.
timeout 10 "$APP_BIN" clock --alarm "$ALARM"
expect "Rings while you're signed in, even when the screen is locked." "the alarm opens for a change"
rig_assert_eq "$(app_procs clock)" 1 "in the window that is open"
rig_key Escape
expect_gone "Rings while you're signed in" "Esc closes it"

# ------------------------------------------------------------- the ringer dies
ringer_end KILL
expect "Alarms aren't working right now." "a ringer that died is said"
expect "Try again" "with a way on"
reply="$(call '{"call":"clock_switch_alarm","args":{"id":'"$ALARM"',"on":false}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"] is not None')" True "nothing can be changed meanwhile"
rig_shot clock-gone
ringer_start
expect "Next alarm in " "it goes on by itself when the ringer is back"
expect_gone "Try again" "and the words are gone"

# ------------------------------------------------------------- its calls and its names
before="$(app_json 's["bridge_errors"]')"
reply="$(call '{"call":"agent_ask","args":{"text":"hi"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "Clock may not ask the assistant"
rig_assert_eq "$(app_json 's["bridge_errors"]')" "$((before + 1))" "and it is counted"
reply="$(app_call_as calculator '{"id":3,"body":{"call":"clock_state"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "the Calculator may not read the alarms"
python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input
rig_shot clock-alarm
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"
clock_closes

echo "clock ok"
