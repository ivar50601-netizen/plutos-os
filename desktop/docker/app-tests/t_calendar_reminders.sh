#!/usr/bin/env bash
# App test: Calendar's reminders, with Calendar closed.
# - One shows when its time comes, even if the desktop starts after that, and only once.
# - A new event is noticed; one that is made after its reminder's time is shown at once, unless it
#   has started.
# - One whose time comes while the screen is locked is shown when it is unlocked.
# - One that was missed shows at the next start, and those that were shown don't show again.
# - Between reminders the program sleeps until the next one.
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
shell_build
app_build

rig_up
export XDG_DATA_HOME="$RIG_RUNTIME/data" XDG_STATE_HOME="$RIG_RUNTIME/state"
DIR="$XDG_DATA_HOME/pikko/calendar/calendars"
SEEN="$XDG_STATE_HOME/pikko/apps/calendar-reminders.json"
LOG="$RIG_OUT/reminders.log"
ASKED="$RIG_OUT/reminders-notify.txt"
: >"$LOG"
rig_mock_start_file "$PWD/desktop/docker/rig/logind_mock.py" org.freedesktop.login1
rig_spawn dbus-monitor --session "interface='org.freedesktop.Notifications',member='Notify'" >"$ASKED"

BIN="$PWD/desktop/target/debug/pikko-reminders"
linked="$(ldd "$BIN" | grep -iE 'gtk|glib|webkit' || true)"
rig_assert_eq "$linked" "" "it runs all the time, so it loads no toolkit"
start() {
  rig_spawn "$BIN" >>"$LOG" 2>&1
  HELPER="$RIG_LAST_PID"
}
stop() {
  kill "$HELPER"
  wait "$HELPER" || true
}
wait_for() { # COMMAND SECONDS WHAT
  rig_wait "$1" "$2" || {
    cat "$LOG" "$ASKED" "$SEEN" >&2 || true
    rig_assert_eq "it didn't happen" "$1" "$3"
  }
}
EVENTS=""
# An event with a reminder ten minutes before, that many seconds from now.
event() { # TITLE SECONDS
  DUE=$(($(date +%s) + $2))
  START=$((DUE + 600))
  EVENTS+="$(printf 'BEGIN:VEVENT\\r\\nUID:%s\\r\\nDTSTART:%s\\r\\nSUMMARY:%s\\r\\nBEGIN:VALARM\\r\\nACTION:DISPLAY\\r\\nTRIGGER:-PT10M\\r\\nEND:VALARM\\r\\nEND:VEVENT\\r\\n' \
    "$1" "$(date -u -d "@$START" +%Y%m%dT%H%M%SZ)" "$1")"
}
# As Calendar writes it: beside the old one, then in its place.
save() {
  printf '%b' "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n${EVENTS}END:VCALENDAR\r\n" >"$DIR/.new.tmp"
  mv "$DIR/.new.tmp" "$DIR/6f1c3f0a-6d0e-4a53-9d8b-0a4f5a3b2c1d.ics"
}
lock() { # true | false
  gdbus call --system -d org.freedesktop.login1 -o /org/freedesktop/login1/session/_3 \
    -m org.freedesktop.login1.Session.SetLockedHint "$1" >/dev/null
}
# How often a program asked for the person's session.
sessions() { grep -c "CALL GetSession" "$RIG_OUT/mock-logind.calls" || true; }
shown() { shell_json 's["notifications"]'; }
banners() { shell_json 's["banners"]'; }
asked() { grep -qx " *string \"$1\"" "$ASKED"; }
# How long it still sleeps, in seconds.
sleeps() { awk '/^clockid:/ { clock = $2 } /^it_value:/ && clock == 0 { gsub(/[(,]/, "", $2); print $2 }' "/proc/$HELPER/fdinfo/"* 2>/dev/null; }

# ------------------------------------------------------------- before the desktop is there
start
wait_for '[ -d "$DIR" ] && [ -f "$SEEN" ] && [ "$(sleeps)" -gt 86400 ]' 20 "with no reminder it sleeps for days"
event Dentist 2
save
wait_for 'grep -q "nobody showed it" "$LOG"' 20 "its time comes with nobody to show it"
AT="$(date -d "@$START" +%-H:%M)"
shell_start
wait_for '[ "$(shown)" = 1 ]' 60 "the desktop shows it when it is there"
wait_for 'asked Dentist && asked "Starts at $AT"' 5 "the event, and when it starts"

# ------------------------------------------------------------- a change, and those that are late
event "Too late" -660
event Soon -60
event Piano 5
save
wait_for '[ "$(shown)" = 3 ] && asked Soon && asked Piano' 30 "new events are noticed: one that is late at once, the other when its time comes"
# The rig's screen is black without it.
wait_for 'rig_shot calendar-reminder && [ "$(rig_pixel calendar-reminder 1300 50)" != "#000000" ]' 5 "on the screen"
event Party 7200
save
wait_for '[ "$(sleeps)" -gt 7000 ] && [ "$(sleeps)" -le 7200 ]' 20 "then it sleeps until the next one"

# ------------------------------------------------------------- behind the lock
lock true
wait_for '[ "$(banners)" = 0 ]' 20 "nothing is on the screen"
BEFORE="$(sessions)"
event Physics -30
save
wait_for '[ "$(sessions)" -gt "$BEFORE" ]' 20 "it asks whether the screen is locked"
! asked Physics || rig_assert_eq shown "not shown" "behind the lock"
lock false
wait_for 'asked Physics && [ "$(banners)" = 1 ]' 20 "it is on the screen after unlocking"
wait_for '[ "$(sleeps)" -gt 6900 ]' 20 "and it sleeps again"

# ------------------------------------------------------------- while it was off
stop
event Swimming 1
save
wait_for '[ "$(date +%s)" -gt "$DUE" ]' 10 "the time of a reminder passes"
start
wait_for '[ "$(shown)" = 5 ] && asked Swimming && grep -q Swimming "$SEEN"' 30 "one that was missed is shown at the start"
stop
cp "$SEEN" "$SEEN.old"
start
wait_for '! cmp -s "$SEEN" "$SEEN.old" && [ "$(sleeps)" -gt 6000 ]' 20 "it starts again"
rig_assert_eq "$(shown)" 5 "and shows none of them a second time"
! asked "Too late" || rig_assert_eq shown "not shown" "an event that had started when it was made"

echo "calendar reminders ok"
