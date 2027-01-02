#!/usr/bin/env bash
# App test: the program side of Clock, with the test app's page in place of its own and the real
# pikko-ringer (t_clock has the page itself).
# - Without a ringer that is said, and the stopwatch and the cities work all the same.
# - The ringer comes: Clock goes on by itself. What others set reaches the page.
# - A ringer that hangs: a change is answered in words, and nothing else waits for it.
# - The page is told at each full minute, and when the desktop changes to 12 hours.
# - `--alarm ID`: for a new window, for a page that can't hear yet, for one that can, for a
#   hidden app; and only once.
# - A hidden Clock isn't told anything.
# - The stopwatch and the cities are kept, for the person alone.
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

LONDON=2643743
MUMBAI=1275339
GONE="Alarms aren't working right now."

ringer_build
app_build
rig_up
export XDG_DATA_HOME="$RIG_RUNTIME/data"
STATE="$XDG_STATE_HOME/pikko/apps/clock.json"
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*
: >"$RIG_OUT/ringer.log"

call() { app_call_as clock "{\"id\":9,\"body\":$1}"; }
answer() { # CALL WANTED-ERROR WHAT
  local reply
  reply="$(call "$1")"
  rig_assert_eq "$(json_get "$reply" 'j["err"]')" "$2" "$3"
}
press() { answer '{"call":"clock_stopwatch","args":{"press":"'"$1"'"}}' None "the stopwatch: $1"; }
# A Python expression over the view v.
view() { json_get "$(call '{"call":"clock_state"}')" "(lambda v: ($1))(j['ok'])"; }
view_is() { # EXPRESSION WANTED SECONDS WHAT
  rig_wait "[ \"\$(view $(printf %q "$1"))\" = $(printf %q "$2") ]" "$3" || {
    tail -20 "$RIG_OUT/app-clock.log" "$RIG_OUT/ringer.log" >&2
    rig_assert_eq "$(view "$1")" "$2" "$4"
  }
}
# How often the page was told how things stand.
told() { app_json 's["event_counts"].get("clock", 0)'; }
told_after() { # COUNT SECONDS WHAT
  rig_wait '[ "$(told)" -gt '"$1"' ]' "$2" || rig_assert_eq "$(told)" "more than $1" "$3"
}
title_is() { # TITLE WHAT
  rig_wait "[ \"\$(app_title)\" = $(printf %q "$1") ]" 30 || {
    tail -20 "$RIG_OUT/app-clock.log" >&2
    rig_assert_eq "$(app_title)" "$1" "$2"
  }
}

# ------------------------------------------------------------- no ringer
app_start clock --alarm 7
title_is "Alarm 7" "a new window is told its alarm"
view_is 'v["ringer"], v["sentence"], v["warn"]' "('gone', \"$GONE\", True)" 15 "a ringer that isn't there is said"
answer '{"call":"clock_start_timer","args":{"seconds":600,"name":""}}' "$GONE" "nothing can be set"
press start
answer '{"call":"clock_add_city","args":{"id":'$LONDON'}}' None "a city"
answer '{"call":"clock_add_city","args":{"id":'$MUMBAI',"at":0}}' None "and one in its old place"
answer '{"call":"clock_add_city","args":{"id":1}}' "Clock doesn't know that city." "a city that isn't there"
rig_assert_eq "$(view '[c["name"] for c in v["cities"]], v["stopwatch"]["runs"]')" "(['Mumbai', 'London'], True)" "they need no ringer"
rig_assert_eq "$(view '[c["apart"] != "" and c["time"] != "" for c in v["cities"]]')" "[True, True]" "with the time there"

# ------------------------------------------------------------- the ringer comes
before="$(told)"
ringer_start
told_after "$before" 10 "the page hears of the ringer by itself"
view_is 'v["ringer"], v["sentence"]' "('here', 'No alarm is on.')" 5 "and goes on"
answer '{"call":"clock_pause_timer","args":{"id":4000000000}}' "That one isn't there any more." "the ringer's own words"

# What somebody else sets.
before="$(told)"
tell StartTimer 600 Rice
told_after "$before" 5 "a timer that was started elsewhere"
view_is '[(t["name"], t["label"], 590000 < t["left_ms"] <= 600000) for t in v["timers"]]' "[('Rice', '10 minute timer', True)]" 5 "is there"
before="$(told)"
answer '{"call":"clock_set_alarm","args":{"id":null,"hour":7,"minute":0,"days":127,"name":"Wake up","on":true}}' None "an alarm is made"
told_after "$before" 5 "the page hears of its own change as well"
view_is '[(a["name"], a["days"], a["on"]) for a in v["alarms"]]' "[('Wake up', 127, True)]" 5 "the alarm is there"

# ------------------------------------------------------------- it hangs
kill -STOP "$RINGER_PID"
# (It will still hear this when it goes on, so it is something that changes nothing.)
call '{"call":"clock_pause_timer","args":{"id":4000000000}}' >"$RIG_OUT/clock-slow.json" &
SLOW=$!
sleep 0.5
press lap
kill -0 "$SLOW" 2>/dev/null || rig_assert_eq "$(cat "$RIG_OUT/clock-slow.json")" "no answer yet" "the stopwatch doesn't wait for the ringer"
wait "$SLOW"
rig_assert_eq "$(json_get "$(cat "$RIG_OUT/clock-slow.json")" 'j["err"]')" "$GONE" "a change that isn't taken is said"
view_is 'v["ringer"], len(v["alarms"])' "('gone', 1)" 30 "a ringer that hangs is said, with the alarms as they were"
kill -CONT "$RINGER_PID"
view_is 'v["ringer"]' here 40 "and it goes on when the ringer does"

# ------------------------------------------------------------- 12 hours, and a full minute
before="$(told)"
gsettings set org.gnome.desktop.interface clock-format 12h
told_after "$before" 10 "the page hears of a change to 12 hours"
rig_assert_eq "$(view 'v["h12"], v["time"][-3:] in (" AM", " PM")')" "(True, True)" "its times have AM and PM"
gsettings set org.gnome.desktop.interface clock-format 24h
view_is 'v["h12"], v["time"].count(" ")' "(False, 0)" 10 "and back"
# Up to a second before the full minute nothing happens; then the page is told, and once more
# when the ringer has said its part.
sleep "$(python3 -c 'import time; print(max(0, 58 - time.time() % 60))')"
before="$(told)"
minute="$(date +%M)"
rig_wait '[ "$(date +%M)" != '"$minute"' ]' 61
told_after "$before" 2 "the page is told at a full minute"
sleep 3
rig_assert_eq "$(told | python3 -c 'import sys; print(int(sys.stdin.read()) - '"$before"' <= 2)')" True "and not over and over"

# ------------------------------------------------------------- --alarm
answer '{"call":"app_ready"}' None "the page begins again"
timeout 10 "$APP_BIN" clock --alarm 8
sleep 1
title_is "Alarm 7" "a page that doesn't listen yet isn't told"
view 'v["time"]' >/dev/null
title_is "Alarm 8" "until it does"
timeout 10 "$APP_BIN" clock --alarm 9
title_is "Alarm 9" "a page that listens is told at once"
rc=0
timeout 10 "$APP_BIN" clock --alarm seven >/dev/null 2>&1 || rc=$?
rig_assert_eq "$rc" 2 "an alarm is a number"
rig_assert_eq "$(app_procs clock), $(app_json 'len(s["windows"])')" "1, 1" "it is one window all the time"

# ------------------------------------------------------------- hidden
app_action hidden true
rig_wait '[ "$(app_json "len(s[\"web_process_pids\"])")" = 0 ]' 5 || rig_assert_eq "$(app_state)" "no web process" "Clock is hidden"
before="$(told)"
tell StartTimer 900 Bread
sleep 2
rig_assert_eq "$(told)" "$before" "a hidden Clock isn't told"
timeout 10 "$APP_BIN" clock --alarm 10
title_is "Alarm 10" "its new page learns the alarm with its launch"
rig_assert_eq "$(json_get "$(call '{"call":"app_ready"}')" 'j["ok"]["launch"]')" "{'alarm': None}" "and only once"
view_is '[t["name"] for t in v["timers"]]' "['Rice', 'Bread']" 5 "what was set meanwhile is there"

rig_assert_eq "$(app_json 's["bridge_errors"]')" 0 "every call was one Clock may make"

# ------------------------------------------------------------- kept
rig_assert_eq "$(stat -c '%a %n' "$(dirname "$STATE")" "$STATE" | tr '\n' ' ')" "700 $(dirname "$STATE") 600 $STATE " "only the person can read it"
kill "$APP_PID"
wait "$APP_PID" 2>/dev/null || true
app_start clock
rig_wait '[[ "$(app_title)" =~ ^Count\ [0-9]+$ ]]' 30 || rig_assert_eq "$(app_title)" "Count N" "a window without an alarm"
rig_assert_eq "$(view '[c["name"] for c in v["cities"]], v["stopwatch"]["runs"], len(v["stopwatch"]["laps"])')" "(['Mumbai', 'London'], True, 1)" "the cities and the stopwatch are as they were"
rig_assert_eq "$(view 'v["stopwatch"]["elapsed_ms"] > 20000')" True "and it went on"

echo "clock_host ok"
