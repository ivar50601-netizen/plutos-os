#!/usr/bin/env bash
# Do-it-yourself mode on the real Office (Task 33). A lesson's step is a mark
# and then a wait, in the helper, for the student's own press: `pressed
# export.pdf`. The helper is driven as agentd drives it (`drive`), with a
# workbook open in Office, first in English and then with the UI in Tamil:
#   same_lesson_runs_in_tamil_ui   the step is named by its key, so the same
#                                  lesson's wait ends the same way in both,
#                                  while the button's words are Tamil
#   agent_invoke_does_not_count_as_student_press
#                                  the agent's press by name (an invoke) runs
#                                  in the middle of a wait for the student's
#                                  press of the same button, and the wait
#                                  times out
#   advances_only_on_student_press the student's own press (Enter on the
#                                  focused button: their keyboard) ends it
# (The rig has no export program, so no PDF is made either way: the page's
# click runs, and the export says so in its notice.)
# The rig has no physical keyboard: the key goes in with wtype, and the
# compositor's test hook is told a hardware key came (`hw key`), as libinput
# would. Tamil needs no installed locale: the app host gives WebKit the
# session's languages (LANGUAGE).
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../app-tests/apphost.sh
. desktop/docker/app-tests/apphost.sh
# shellcheck source=pap_lib.sh
. desktop/docker/cc-tests/pap_lib.sh
PAP_TMP="$(mktemp -d /tmp/cc-show-me.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || diagnostics; exec 5>&-; rig_down; rm -rf "$PAP_TMP"' EXIT
diagnostics() {
  local f
  for f in "$PAP_TMP/wait.out" "$PAP_TMP/wait.err" "$PAP_TMP/invoke.out" "$RIG_OUT/app-office.log" "$RIG_RUNTIME/guard.json.bars"; do
    echo "--- $f" >&2
    tail -n 40 "$f" 2>/dev/null | cut -c -600 >&2 || echo "(none)" >&2
  done
}
fail() { echo "$*" >&2; exit 1; }

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"

if [ ! -f "${PIKKO_UI_DIST:-$PWD/desktop/ui/dist}/apps/office/index.html" ]; then
  echo "t_show_me: the UI build has no Office page; run desktop/docker/ui-run.sh npm run build:test" >&2
  exit 1
fi

export CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
pap_build "$PAP_TMP"
shell_build
app_build
APP_BIN="$(pap_app_bin "$APP_BIN")"
rig_up --trusted
rig_wait '[ -S "$PIKKO_LABWC_TEST_SOCK" ]' 10 || fail "no test socket"
shell_start
pap_admin_up
pap_grant org.pikkoos.Office 7
echo '{}' >"$RIG_RUNTIME/guard.json"
export XDG_SESSION_TYPE=wayland
export HOME="$RIG_RUNTIME/home"
BOOK="$HOME/Documents/Marks.pikkosheet"
mkdir -p "$HOME/Documents"
python3 -I - "$BOOK" <<'PY'
import json, sys, zipfile

def cell(row, col, text):
    return {"row": row, "col": col, "input": text, "fmt": "General", "bold": False}

cells = [cell(0, 0, "Name"), cell(0, 1, "Mark"), cell(1, 0, "Asha"), cell(1, 1, "40")]
body = {"format_version": 1, "title": "Marks",
        "sheets": [{"name": "Sheet1", "col_widths": [], "cells": cells, "charts": []}]}
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("body.json", json.dumps(body))
PY

# hw KIND: the compositor's test hook hears a hardware KIND (key, motion).
hw() {
  python3 -I - "$PIKKO_LABWC_TEST_SOCK" "hw $1" <<'PY'
import socket, sys

s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall((sys.argv[2] + "\n").encode())
PY
}

# One named action, as the agent asks it: `$1` on the node keyed `$2`.
pap() {
  "$DRIVE" --fake-guard "$RIG_RUNTIME/guard.json" \
    "{\"PapInvoke\": {\"app_id\": \"org.pikkoos.Office\", \"verb\": \"$1\", \"params\": {}, \"timeout_ms\": 2000, \"key\": \"$2\"}}" |
    tail -n 1
}

# Opens Office's Export menu, where Export PDF is; it closes with every press.
export_menu() {
  local out
  out="$(pap press export.menu)"
  echo "$out" | grep -qi '"done"' || fail "the Export menu didn't open: $out"
  rig_wait '[ -n "$(name_of export.pdf)" ]' 30 || fail "the Export menu shows no Export PDF"
}

# The keyed node `$1`'s name in what the helper reads of Office.
name_of() {
  "$DRIVE" --fake-guard "$RIG_RUNTIME/guard.json" pap-dump app:org.pikkoos.Office 3000 2>/dev/null |
    jq -rs --arg k "$1" '[.[].nodes // [] | .[] | select(.key == $k) | .name] | first // ""'
}

# The lesson's step, in the background: the helper (as agentd starts it)
# reads the desktop once the file GO is there, then waits at most `$1` ms for
# `pressed export.pdf`. Its answer goes to wait.out, its trace to wait.err.
WAIT_PID=""
# With LESSON_CONFIG set, the helper is told first that this is a lesson.
LESSON_CONFIG=""
wait_begin() {
  rm -f "$PAP_TMP/go" "$PAP_TMP/wait.out" "$PAP_TMP/wait.err"
  # shellcheck disable=SC2086 # LESSON_CONFIG is one request or nothing
  "$DRIVE" --fake-guard "$RIG_RUNTIME/guard.json" $LESSON_CONFIG "wait:$PAP_TMP/go" pap-tree \
    "{\"op\": \"pap_wait\", \"cond\": \"pressed export.pdf\", \"timeout_ms\": $1}" \
    >"$PAP_TMP/wait.out" 2>"$PAP_TMP/wait.err" &
  WAIT_PID=$!
  sleep 2 # the helper is up and has its rings
  touch "$PAP_TMP/go"
  rig_wait 'grep -q "wait begins" "$PAP_TMP/wait.err"' 20 || fail "the wait never began: $(tail -n 3 "$PAP_TMP/wait.out")"
  sleep 0.5 # its bar and its look at the focus come right after
}
# The wait's outcome: true, timed_out, or what it said.
wait_end() {
  [ -z "$WAIT_PID" ] || wait "$WAIT_PID" || true
  tail -n 1 "$PAP_TMP/wait.out" |
    jq -r 'if .kind == "pap_waited" then (.value.outcome | if type == "object" then keys[0] else . end) else tostring end' 2>/dev/null ||
    tail -n 1 "$PAP_TMP/wait.out"
}

# One lesson in the language `$1` (as LANGUAGE): the steps' outcomes, in
# order, one word each, in LESSON. `$2` is what Export PDF is called in it.
LESSON=""
lesson() {
  local lang="$1" words="$2" got=() out
  LANGUAGE="$lang" APP_PAGE="" app_start office "$BOOK"
  rig_wait 'app_title | grep -q "^Marks"' 60 || fail "the workbook did not open ($lang)"
  rig_wait '[ -n "$(name_of export.menu)" ]' 30 || fail "Office shows no Export menu ($lang)"
  export_menu
  rig_wait '[ "$(name_of export.pdf)" = "$words" ]' 30 ||
    fail "Export PDF is called \"$(name_of export.pdf)\" in $lang, not \"$words\""

  # ---- advances_only_on_student_press: Enter on the focused Export PDF.
  # First, before the export's notice (no export program in the rig) shows.
  out="$(pap focus export.pdf)"
  echo "$out" | grep -qi '"done"' || fail "export.pdf took no focus ($lang): $out"
  wait_begin 20000
  hw key
  rig_key Return
  # The wait is this shell's child: waited for here, not in a subshell.
  wait "$WAIT_PID" || true
  WAIT_PID=""
  got+=("$(wait_end)")

  # ---- agent_invoke_does_not_count_as_student_press
  # One helper answers one request at a time, as agentd asks, so the agent
  # can never invoke during its own wait. The test-hook helper holds the
  # press it is asked for (PIKKO_HELPER_TEST_INVOKE_IN_NEXT_WAIT_MS) and runs
  # it, for real, that long into the next wait: the page clicks Export PDF
  # while the helper waits for the student's press of it.
  export_menu
  PIKKO_HELPER_TEST_INVOKE_IN_NEXT_WAIT_MS=700 "$DRIVE" --fake-guard "$RIG_RUNTIME/guard.json" \
    "{\"PapInvoke\": {\"app_id\": \"org.pikkoos.Office\", \"verb\": \"press\", \"params\": {}, \"timeout_ms\": 2000, \"key\": \"export.pdf\"}}" \
    "{\"op\": \"pap_wait\", \"cond\": \"pressed export.pdf\", \"timeout_ms\": 5000}" \
    >"$PAP_TMP/invoke.out" 2>"$PAP_TMP/wait.err"
  grep -q 'held invoke ran during the wait: Ok(Done' "$PAP_TMP/wait.err" ||
    fail "the agent's press didn't run during the wait ($lang): $(grep -a 'held invoke' "$PAP_TMP/wait.err")"
  cp "$PAP_TMP/invoke.out" "$PAP_TMP/wait.out"
  got+=("$(WAIT_PID="" wait_end)")

  # Gone for good, so the next start is a new Office (one runs at a time).
  kill "$APP_PID" 2>/dev/null || true
  rig_wait '! rig_bus_has session "$APP_BUS"' 20 || fail "Office didn't quit ($lang)"
  LESSON="${got[*]}"
}

lesson en "Export PDF"
EN="$LESSON"
echo "English: $EN"
rig_assert_eq "$EN" "true timed_out" "the student's press ended the wait; the invoke didn't"
lesson ta "PDF ஆக ஏற்றுமதி செய்"
TA="$LESSON"
echo "Tamil: $TA"
# ---- same_lesson_runs_in_tamil_ui
rig_assert_eq "$TA" "$EN" "the same lesson runs the same in Tamil"

# ---- a_lessons_click_moves_it_on (ADR-0040)
# In a lesson the helper expects the person's mouse too: a button press
# heard during the wait (hw button, as libinput reports one) doesn't pause
# it, and their press of Export PDF ends it. Outside a lesson the same
# button press ends the wait as Interrupted (t_pause_latch). The assistant's
# own named action is refused while the lesson lasts.
LANGUAGE=en APP_PAGE="" app_start office "$BOOK"
rig_wait '[ -n "$(name_of export.menu)" ]' 30 || fail "Office did not open again"
export_menu
out="$(pap focus export.pdf)"
echo "$out" | grep -qi '"done"' || fail "export.pdf took no focus: $out"
LESSON_CONFIG='{"op":"pap_config","config":{"invoke_timeout_ms":2000,"settle_ms":150,"canvas_fps":5,"thin_min_nodes":5,"tile_px":64,"lesson":true}}'
wait_begin 20000
hw button
sleep 0.3
hw motion
hw key
rig_key Return
wait "$WAIT_PID" || true
WAIT_PID=""
rig_assert_eq "$(wait_end)" true "a click and a key in a lesson move it on"
grep -q '^needs_you Your turn: press "Export PDF"\.$' "$RIG_RUNTIME/guard.json.bars" ||
  fail "the lesson's bar still asks for the keyboard: $(tail -n 2 "$RIG_RUNTIME/guard.json.bars")"
# The assistant's own press, in a lesson: refused by the helper itself.
export_menu
out="$("$DRIVE" --fake-guard "$RIG_RUNTIME/guard.json" "$LESSON_CONFIG" \
  "{\"PapInvoke\": {\"app_id\": \"org.pikkoos.Office\", \"verb\": \"press\", \"params\": {}, \"timeout_ms\": 2000, \"key\": \"export.pdf\"}}" | tail -n 1)"
echo "$out" | grep -q "This is a lesson, so I don't use the screen myself." ||
  fail "the helper didn't refuse the assistant's press in a lesson: $out"
LESSON_CONFIG=""
echo "t_show_me: PASS"
