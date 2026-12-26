#!/usr/bin/env bash
# App test: Calendar, its own page and the real backend.
# - An event typed in with the keyboard is in the window and in the calendar's file, in the person's
#   time zone. Deleted, it is gone; Undo brings it back.
# - One that isn't saved yet is there again after Calendar was killed.
# - `pikko-app calendar FILE` shows the file in the window that is open; nothing is added until
#   Add, which says what it did.
# - The page follows a change to 12 hours.
# - Calendar may only make its own calls, and atspi_check finds nothing without a name.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=apphost.sh
. desktop/docker/app-tests/apphost.sh
trap rig_down EXIT

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/calendar/index.html" ]; then
  echo "t_calendar: the UI build has no Calendar page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi
shell_build
app_build

rig_up
export XDG_DATA_HOME="$RIG_RUNTIME/data" TZ=Asia/Kolkata PIKKO_TEST_PICK="$RIG_RUNTIME/again.ics"
shell_start

# "role:name" and "role:text" of every node of the app, each on one line.
says() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and n["name"].startswith("pikko-app"))
    if inside:
        yield from (n["role"] + ":" + " ".join(n[k].split()) for k in ("name", "text") if n[k])
    for c in n.get("children", []):
        yield from walk(c, inside)

print("\n".join(walk(json.load(sys.stdin), False)))'
}
shows() { says | grep -q -- "$1"; }
expect() { # PATTERN WHAT [SECONDS]
  rig_wait "shows $(printf %q "$1")" "${3:-15}" || {
    tail -20 "$RIG_OUT/app-calendar.log" >&2
    says >&2 || true
    rig_shot calendar-failed || true
    rig_assert_eq "not there" "$1" "$2"
  }
}
kept() { { grep -rh -- "$1" "$XDG_DATA_HOME/pikko/calendar/calendars" || true; } | wc -l; }
kept_is() { # PATTERN COUNT WHAT
  rig_wait "[ \"\$(kept $(printf %q "$1"))\" = $2 ]" 15 || rig_assert_eq "$(kept "$1")" "$2" "$3"
}

APP_PAGE="" app_start calendar
expect "^heading:Today, " "Calendar opens on today" 60
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

# ------------------------------------------------------------- an event, with the keyboard
# The first key may be lost while the window takes the keyboard.
rig_wait 'rig_key ctrl+n; shows "^heading:New event$"' 30 || expect "^heading:New event$" "Ctrl+N"
rig_type "Dentist"
rig_key Return
kept_is "SUMMARY:Dentist" 1 "the event is in the calendar's file"
kept_is "DTSTART;TZID=Asia/Kolkata:$(date +%Y%m%d)T" 1 "today, where the person is"
expect ":Dentist" "and in the window"
rig_shot calendar-event
# It has the keyboard: open it, then past Change to Delete.
rig_key Return
expect "^heading:Dentist$" "Enter opens it"
rig_key Tab
rig_key Tab
rig_key Return
expect "Deleted: Dentist" "Delete"
kept_is "SUMMARY:Dentist" 0 "takes it out of the file"
rig_key ctrl+z
kept_is "SUMMARY:Dentist" 1 "and Ctrl+Z puts it back"

# ------------------------------------------------------------- a kill before the save
FORM="$XDG_STATE_HOME/pikko/apps/calendar-form.json"
rig_key ctrl+n
expect "^heading:New event$" "Ctrl+N again"
rig_type "Flute"
rig_wait 'grep -q Flute "$FORM"' 10 || rig_assert_eq "not kept" "Flute" "what is typed is kept"
kill -KILL "$APP_PID"
rig_wait '! kill -0 "$APP_PID" 2>/dev/null' 10 || rig_assert_eq "alive" "gone" "Calendar was killed"
APP_PAGE="" app_start calendar
expect ":Flute" "what was typed is there again" 60
kept_is "SUMMARY:Flute" 0 "and it isn't saved yet"
rig_wait 'rig_key Return; rig_wait "[ \"\$(kept SUMMARY:Flute)\" = 1 ]" 3' 30 || rig_assert_eq "$(kept SUMMARY:Flute)" 1 "Enter saves it"
rig_wait '[ ! -e "$FORM" ]' 10 || rig_assert_eq there gone "nothing is left to save"

# ------------------------------------------------------------- a file from Files
event() { # UID START TITLE
  printf 'BEGIN:VEVENT\r\nUID:%s\r\nDTSTART:%s\r\nSUMMARY:%s\r\nEND:VEVENT\r\n' "$@"
}
{
  printf 'BEGIN:VCALENDAR\r\nVERSION:2.0\r\n'
  event one "$(date -d tomorrow +%Y%m%d)T060000Z" "<b>Swimming</b>"
  event two "$(date -d tomorrow +%Y%m%d)T080000Z" "Lunch"
  event three soon "Not a time"
  printf 'END:VCALENDAR\r\n'
} >"$RIG_RUNTIME/again.ics"
timeout 10 "$APP_BIN" calendar "$RIG_RUNTIME/again.ics"
# Shown first: nothing of it is kept until Add.
expect "Add 2 events to your calendar? 1 event couldn't be read." "what the file would add, and what couldn't be read"
expect "<b>Swimming</b>" "its events, a title as it was written"
rig_assert_eq "$(app_procs calendar)" 1 "in the window that is open"
kept_is "SUMMARY:Lunch" 0 "nothing is added before Add"
call() { app_call_as calendar "{\"id\":9,\"body\":$1}"; }
reply="$(call '{"call":"calendar_add"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["message"]')" \
  "Added 2 events. 1 event couldn't be read." "what was added"
kept_is "SUMMARY:Lunch" 1 "Add added it"
rig_shot calendar-imported

reply="$(call '{"call":"calendar_import"}')"
rig_assert_eq "$(json_get "$reply" 'j["ok"]["message"]')" \
  "Nothing new: those 2 events are here already. 1 event couldn't be read." "Import… with the same file"

# ------------------------------------------------------------- 12 hours
gsettings set org.gnome.desktop.interface clock-format 12h
expect "<b>Swimming</b>.*11:30 AM" "the page follows a change to 12 hours"

# ------------------------------------------------------------- its calls and its names
reply="$(call '{"call":"agent_ask","args":{"text":"hi"}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "Calendar may not ask the assistant"
reply="$(app_call_as clock '{"id":3,"body":{"call":"calendar_view","args":{"from":"2026-12-21","days":7}}}')"
rig_assert_eq "$(json_get "$reply" 'j["err"]')" "This app can't do that." "Clock may not read the calendar"
python3 desktop/docker/rig/atspi_check.py --app pikko-app --allow-webkit-input \
  --require "push button:New event" --require "push button:Import…"
rig_assert_eq "$(app_json 's["refused_loads"]')" "[]" "nothing was loaded from outside pikko://"

echo "calendar ok"
