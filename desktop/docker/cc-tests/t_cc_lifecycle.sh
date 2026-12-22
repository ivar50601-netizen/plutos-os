#!/usr/bin/env bash
# Lifecycle (Task 36): agentd or the helper dying mid-session, a share starting,
# the helper's idle close and the 0-at-rest rule. The real CLI, agentd with a
# scripted pretend model, the real helper and shell on the trusted layout, and
# the practice pages; the shell reads a fake pw-dump from PIKKO_PW_DUMP.
#   agentd_exit_mid_session_hides_bar_and_releases_holds
#   helper_killed_mid_session_ends_the_session_in_words
#   agentd_exit_75_for_an_update_does_the_same
#   sharing_refuses_at_start_and_stops_mid_session
#   helper_exits_30s_after_last_use   (PIKKO_CC_IDLE_CLOSE_MS=2000)
#   helper_not_running_at_rest_and_bar_view_absent
# shellcheck disable=SC2016,SC2034
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lib.sh
. desktop/docker/cc-tests/lib.sh
# shellcheck source=cc_lib.sh
. desktop/docker/cc-tests/cc_lib.sh

TMP="$(mktemp -d /tmp/cc-lifecycle.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; rig_down; rm -rf "$TMP"' EXIT
diagnostics() {
  local f
  for f in "$TMP/agentd.log" "$TMP/shell.log" "$RIG_OUT/shell.log" "$RIG_OUT/labwc.log" "$TMP/events.jsonl" "$TMP/practice.log"; do
    echo "--- $f" >&2
    tail -n 40 "$f" >&2 2>/dev/null || echo "(none)" >&2
  done
  echo "--- bar: $(shell_json 's["cc_bar"]' 2>&1)" >&2
}

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
PRACTICE=org.pikkoos.CcPractice
SCRIPTS=desktop/docker/cc-tests/scripts
END_PHASES="Done HandedOver GaveUp Stopped LimitReached"

shell_build
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
# The helper last: with test-hooks it prints pause_latency_ms (agentd starts it
# from beside itself and shares its stderr).
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks
PROBE="$PWD/core/target/debug/examples/probe"
PIKKO="$PWD/core/target/debug/pikko"
AGENTD_BIN="$PWD/core/target/debug/agentd"

export PIKKO_LABWC_TEST_SOCK="$TMP/hook.sock"
export GTK_A11Y=atspi
rig_up --trusted --outputs 1
# These tests are of the screenshot loop; the text loop is on by default.
cc_screenshot_loop
rig_wait '[ -S "$PIKKO_LABWC_TEST_SOCK" ]' 10 || { echo "no test socket" >&2; exit 1; }
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
PW_FIXTURE="$TMP/pw-dump.json"
echo '[]' >"$PW_FIXTURE"
export PIKKO_PW_DUMP="$PW_FIXTURE"

rig_spawn "$PROBE" toplevels >"$TMP/probe.out" 2>"$TMP/probe.log"
win_by_title() { jq -c --arg t "$1" 'select(.app_id == "'"$PRACTICE"'" and .title == $t)' "$TMP/probe.out" 2>/dev/null | tail -n 1; }

shell_start
cc_pair_setup

# hw KIND: the compositor's hardware-event hook (what the libinput handlers call).
hw() {
  python3 - "$PIKKO_LABWC_TEST_SOCK" "hw $1" <<'PY'
import socket
import sys

s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall((sys.argv[2] + "\n").encode())
PY
}

LOG="$TMP/practice.log"
EVENTS="$TMP/events.jsonl"
PAGES=()
AGENTD_PID=""
CC_WATCH_PID=""
PRESS_ID=100

stop_pages() {
  local p
  for p in "${PAGES[@]:-}"; do
    [ -z "$p" ] || { kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; }
  done
  PAGES=()
}

page_up() { # page_up PAGE TITLE
  local page="$1" title="$2" out="$TMP/page-$1.out"
  : >"$out"
  rig_spawn python3 desktop/docker/rig/practice/practice_app.py --page "$page" --log "$LOG" >"$out" 2>&1
  PAGES+=("$RIG_LAST_PID")
  rig_wait 'grep -q "^ready" "$out"' 30 || { cat "$out" >&2; echo "page $page did not start" >&2; exit 1; }
  rig_wait '[ -n "$(win_by_title "$title")" ]' 20 || { echo "the compositor never listed the $page window" >&2; exit 1; }
}

start_agentd() {
  [ -z "$AGENTD_PID" ] || { kill "$AGENTD_PID" 2>/dev/null || true; wait "$AGENTD_PID" 2>/dev/null || true; }
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud "$@" >>"$TMP/agentd.log" 2>&1
  AGENTD_PID="$RIG_LAST_PID"
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "agentd did not start" >&2; exit 1; }
}

reset() {
  stop_pages
  [ -z "$CC_WATCH_PID" ] || { kill "$CC_WATCH_PID" 2>/dev/null || true; wait "$CC_WATCH_PID" 2>/dev/null || true; CC_WATCH_PID=""; }
  [ -z "$AGENTD_PID" ] || { kill "$AGENTD_PID" 2>/dev/null || true; wait "$AGENTD_PID" 2>/dev/null || true; AGENTD_PID=""; }
  pkill -f pikko-input-helper 2>/dev/null || true
  cc_call Bar hidden "" >/dev/null 2>&1 || true
  : >"$LOG"
  : >"$TMP/agentd.log"
  rig_wait '[ "$(bar)" = hidden ]' 10 || true
}

# begin SCRIPT GOAL [AGENTD_ARG…]: agentd with that script, a watcher, `pikko do GOAL`, the start yes.
begin() {
  local script="$1" goal="$2"
  shift 2
  start_agentd --fake-vision-script "$SCRIPTS/$script" --fake-vision-text "(pretend description)" "$@"
  rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
  cc_watch "$EVENTS"
  local rc=0
  CC_DO_OUT="$("$PIKKO" "do" "$goal" 2>&1)" || rc=$?
  rig_assert_eq "$rc" 3 "pikko do asks first (exit 3): $CC_DO_OUT"
  cc_answer_start >/dev/null
}

wait_end() {
  rig_wait 'case " $END_PHASES " in *" $(cc_phase "$EVENTS") "*) true ;; *) false ;; esac' "${1:-90}" \
    || { echo "the session never ended; phase: $(cc_phase "$EVENTS")" >&2; exit 1; }
}

bar() { shell_json 's["cc_bar"]'; }
every_bar() { shell_json "len([x for x in s['surfaces'] if x['kind'] == 'ccbar'])"; }
clicks() { { grep -c '^click:Apply$' "$LOG" 2>/dev/null || true; } | head -n 1; }
paused_ever() { jq -e 'select(.type == "session" and .data.phase == "paused")' "$EVENTS" >/dev/null 2>&1; }
# press CALL: the bar's own button, as its page presses it.
press() { PRESS_ID=$((PRESS_ID + 1)); shell_call_as ccbar "{\"id\":$PRESS_ID,\"body\":{\"call\":\"$1\"}}" >/dev/null; }
now_ms() { python3 -c "import time; print(int(time.time()*1000))"; }
# latency: the helper's last pause_latency_ms in agentd.log.
latency() { grep '^pause_latency_ms=' "$TMP/agentd.log" | tail -n 1 | cut -d= -f2; }
# working_with_a_click: the session is working and has made its first click (the bar is armed).
working_with_a_click() {
  rig_wait '[ "$(bar)" = working ]' 30 || { echo "the bar never showed working (bar: $(bar))" >&2; exit 1; }
  rig_wait '[ "$(clicks)" -ge 1 ]' 30 || { echo "the session never clicked" >&2; exit 1; }
  sleep 0.5 # the helper's input watcher has answered
}

"$PIKKO" screen-access on
"$PIKKO" models set cloud_vision_model fake/vision >/dev/null 2>&1 || true


HELPER_RE='/pikko-input-helper( |$)'
helper_pids() { pgrep -f "$HELPER_RE" 2>/dev/null || true; }
# A copy of agentd and the helper under their own names, so a test can replace
# agentd's file and the helper still sits beside it (and agentd's comm stays "agentd").
mkdir -p "$TMP/bin"
cp "$AGENTD_BIN" "$TMP/bin/agentd"
cp "$PWD/core/target/debug/pikko-input-helper" "$TMP/bin/pikko-input-helper"
SHARE_NODE='[{"id":50,"type":"PipeWire:Interface:Node","info":{"state":"running","props":{"media.class":"Video/Source","application.process.id":99999,"node.name":"someone-elses-share"}}}]'

"$PIKKO" screen-access on
"$PIKKO" models set cloud_vision_model fake/vision >/dev/null 2>&1 || true

# held_banner: a notification sent under the session's hold, counted in HELD0/NOTES0.
# ---- agentd_exit_mid_session_hides_bar_and_releases_holds
reset
page_up settings "Practice Settings"
begin slow-clicks.json "Press Apply a few times" --fake-vision-step-delay-ms 3000
working_with_a_click
HELD0="$(shell_json 's["held"]')"
NOTES0="$(shell_json 's["notifications"]')"
notify-send -a Mail "Held until agentd dies" "In the history after"
rig_wait '[ "$(shell_json "s[\"held\"]")" = "$((HELD0 + 1))" ]' 10 || { echo "the notification was not held" >&2; exit 1; }
rig_assert_eq "$(shell_json 's["banners"]')" 0 "no banner during the session"
[ -n "$(helper_pids)" ] || { echo "no helper is running mid-session" >&2; exit 1; }
kill -9 "$AGENTD_PID"
wait "$AGENTD_PID" 2>/dev/null || true
AGENTD_PID=""
T0="$(now_ms)"
# The shell calls agentd gone after 2.5 s of silence (SHARE_FRESH in
# desktop/shell/src/host/cc.rs). Allow 5 s so a slow runner has room to spare;
# the time it really took is printed below.
rig_wait '[ "$(bar)" = hidden ]' 5 || { echo "the bar is still up 5 s after agentd died (bar: $(bar))" >&2; exit 1; }
echo "bar hidden $(($(now_ms) - T0)) ms after kill -9 agentd"
rig_wait '[ "$(every_bar)" = 0 ]' 2 || { echo "a bar view is still open" >&2; exit 1; }
rig_wait '[ "$(shell_json "s[\"notifications\"]")" -gt "$NOTES0" ]' 5 || { echo "the held notification did not reach the history" >&2; exit 1; }
rig_assert_eq "$(shell_json 's["banners"]')" 0 "the held one does not pop up late"
rig_wait '[ -z "$(helper_pids)" ]' 5 || { echo "the helper outlived agentd" >&2; exit 1; }
notify-send -a Mail "After agentd died" "Shows as a banner again"
rig_wait '[ "$(shell_json "s[\"banners\"]")" = 1 ]' 10 || { echo "banners are still held" >&2; exit 1; }
echo "ok: agentd_exit_mid_session_hides_bar_and_releases_holds"

# ---- helper_killed_mid_session_ends_the_session_in_words
reset
page_up settings "Practice Settings"
begin slow-clicks.json "Press Apply a few times" --fake-vision-step-delay-ms 3000
working_with_a_click
for p in $(helper_pids); do kill -9 "$p"; done
wait_end 20
echo "phase $(cc_phase "$EVENTS"): $(cc_text "$EVENTS")"
case "$(cc_phase "$EVENTS")" in Stopped | GaveUp) ;; *) echo "the session did not end in the right phase" >&2; exit 1 ;; esac
case "$(cc_text "$EVENTS")" in *"The screen helper stopped, so I stopped."*) ;; *) echo "the words are wrong: $(cc_text "$EVENTS")" >&2; exit 1 ;; esac
rig_wait '[ "$(bar)" = hidden ] && [ "$(every_bar)" = 0 ]' 4 || { echo "the bar is still up (bar: $(bar))" >&2; exit 1; }
N="$(clicks)"
sleep 4
rig_assert_eq "$(clicks)" "$N" "nothing is clicked once the helper is gone"
[ -z "$(helper_pids)" ] || { echo "a new helper was started just to hide the bar" >&2; exit 1; }
echo "ok: helper_killed_mid_session_ends_the_session_in_words"

# ---- agentd_exit_75_for_an_update_does_the_same
reset
page_up settings "Practice Settings"
AGENTD_BIN_SAVED="$AGENTD_BIN"
AGENTD_BIN="$TMP/bin/agentd"
export PIKKO_RESTART_CHECK_MS=300
begin slow-clicks.json "Press Apply a few times" --fake-vision-step-delay-ms 3000
unset PIKKO_RESTART_CHECK_MS
AGENTD_BIN="$AGENTD_BIN_SAVED"
working_with_a_click
HELD0="$(shell_json 's["held"]')"
NOTES0="$(shell_json 's["notifications"]')"
notify-send -a Mail "Held until the update" "In the history after"
rig_wait '[ "$(shell_json "s[\"held\"]")" = "$((HELD0 + 1))" ]' 10 || { echo "the notification was not held" >&2; exit 1; }
touch "$TMP/bin/agentd" # the file changed under it: an update landed
rc=0
for _ in $(seq 1 100); do
  kill -0 "$AGENTD_PID" 2>/dev/null || break
  sleep 0.1
done
kill -0 "$AGENTD_PID" 2>/dev/null && { echo "agentd did not restart for the update" >&2; exit 1; }
wait "$AGENTD_PID" || rc=$?
AGENTD_PID=""
rig_assert_eq "$rc" 75 "agentd exits 75 for an update"
rig_wait '[ "$(bar)" = hidden ] && [ "$(every_bar)" = 0 ]' 3 || { echo "the bar is still up after exit 75 (bar: $(bar))" >&2; exit 1; }
rig_wait '[ "$(shell_json "s[\"notifications\"]")" -gt "$NOTES0" ]' 5 || { echo "the held notification did not reach the history" >&2; exit 1; }
rig_wait '[ -z "$(helper_pids)" ]' 5 || { echo "the helper outlived agentd" >&2; exit 1; }
echo "ok: agentd_exit_75_for_an_update_does_the_same"

# ---- sharing_refuses_at_start_and_stops_mid_session
reset
page_up settings "Practice Settings"
echo "$SHARE_NODE" >"$PW_FIXTURE"
start_agentd --fake-vision-script "$SCRIPTS/click-20.json" --fake-vision-text "(pretend description)"
rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
SHARED_OUT="$("$PIKKO" "do" "Press Apply twenty times" 2>&1)" || true
case "$SHARED_OUT" in *"Your screen is being shared with someone else, so I stopped."*) ;; *) echo "pikko do did not refuse while shared: $SHARED_OUT" >&2; exit 1 ;; esac
[ -z "$("$PIKKO" pending --ids 2>/dev/null | head -n 1)" ] || { echo "a refused do left a question pending" >&2; exit 1; }
echo "ok: sharing refuses at start"
# Mid-session: the share appears after the session has begun.
echo '[]' >"$PW_FIXTURE"
reset
page_up settings "Practice Settings"
begin slow-clicks.json "Press Apply a few times" --fake-vision-step-delay-ms 3000
working_with_a_click
echo "$SHARE_NODE" >"$PW_FIXTURE"
wait_end 40
echo "phase $(cc_phase "$EVENTS"): $(cc_text "$EVENTS")"
case "$(cc_text "$EVENTS")" in *"Your screen is being shared with someone else, so I stopped."*) ;; *) echo "the sharing words are wrong: $(cc_text "$EVENTS")" >&2; exit 1 ;; esac
rig_wait '[ "$(bar)" = hidden ]' 5 || { echo "the bar is still up (bar: $(bar))" >&2; exit 1; }
N="$(clicks)"
sleep 4
rig_assert_eq "$(clicks)" "$N" "nothing is clicked after the share began"
# --even-while-sharing runs (the share is still there).
reset
page_up settings "Practice Settings"
start_agentd --fake-vision-script "$SCRIPTS/click-20.json" --fake-vision-text "(pretend description)"
rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
cc_watch "$EVENTS"
CC_DO_OUT="$("$PIKKO" "do" --even-while-sharing "Press Apply twenty times" 2>&1)" && DRC=0 || DRC=$?
rig_assert_eq "$DRC" 3 "pikko do --even-while-sharing asks first: $CC_DO_OUT"
cc_answer_start >/dev/null
wait_end 120
rig_assert_eq "$(cc_phase "$EVENTS")" Done "the allowed session finishes while shared ($(cc_text "$EVENTS"))"
rig_assert_eq "$(clicks)" 20 "all twenty clicks landed while shared"
echo '[]' >"$PW_FIXTURE"
echo "ok: sharing_refuses_at_start_and_stops_mid_session"

# ---- helper_exits_30s_after_last_use (PIKKO_CC_IDLE_CLOSE_MS=2000)
reset
page_up settings "Practice Settings"
PIKKO_CC_IDLE_CLOSE_MS=2000 start_agentd --fake-vision-script "$SCRIPTS/bluetooth.json" --fake-vision-text "(pretend description)"
rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true
rig_assert_eq "$(helper_pids)" "" "no helper before the first use"
LOOK_OUT="$("$PIKKO" look 2>&1)" && LRC=0 || LRC=$?
rig_assert_eq "$LRC" 3 "a look asks first: $LOOK_OUT"
LID="$(printf '%s\n' "$LOOK_OUT" | sed -n 's/^Run: pikko approve \(.*\)$/\1/p' | head -n 1)"
"$PIKKO" approve "$LID" >"$TMP/look.out" 2>&1
rig_assert_eq "$(head -n 1 "$TMP/look.out")" "(pretend description)" "the look completes"
[ -n "$(helper_pids)" ] || { echo "the helper was dropped at once, before its idle time" >&2; exit 1; }
rig_wait '[ -z "$(helper_pids)" ]' 8 || { echo "the helper is still running 8 s after its last use (idle close 2 s)" >&2; exit 1; }
echo "ok: helper_exits_30s_after_last_use"

# ---- helper_not_running_at_rest_and_bar_view_absent
reset
rig_assert_eq "$(helper_pids)" "" "no helper at rest, before any session"
rig_assert_eq "$(every_bar)" 0 "no bar view at rest, before any session"
page_up settings "Practice Settings"
PIKKO_CC_IDLE_CLOSE_MS=2000 begin click-20.json "Press Apply twenty times"
wait_end 120
rig_assert_eq "$(cc_phase "$EVENTS")" Done "a session ran ($(cc_text "$EVENTS"))"
rig_wait '[ "$(bar)" = hidden ] && [ "$(every_bar)" = 0 ]' 10 || { echo "a bar view is left after the session" >&2; exit 1; }
rig_wait '[ -z "$(helper_pids)" ]' 8 || { echo "a helper is left at rest after the session" >&2; exit 1; }
rig_assert_eq "$(every_bar)" 0 "no bar view at rest, after a session"
echo "ok: helper_not_running_at_rest_and_bar_view_absent"

echo "cc_lifecycle OK"
