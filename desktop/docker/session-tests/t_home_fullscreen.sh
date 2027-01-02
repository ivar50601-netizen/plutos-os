#!/usr/bin/env bash
# Session test (issue #754): with a full-screen app in front, a Super tap
# brings the home up over it (ADR-0066) with the keyboard in the "Ask
# Plutos" line, covering the whole screen; the app is unchanged under it.
# Esc and a second tap put the home back, and the app has the keyboard
# again.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=home_held.sh
. desktop/docker/session-tests/home_held.sh
trap rig_down EXIT

home_held_up 1

# The test app's text area is this colour (testapp.py --record).
APP_COLOUR="#13579B"
APP_TEXT="$RIG_RUNTIME/whole.txt"
rig_spawn python3 "$TESTAPP" --fullscreen --record "$APP_TEXT" "Whole" >"$RIG_OUT/testapp-whole.log" 2>&1
expect_front "Whole" "the full-screen app is in front"
rig_wait 'rig_shot_output before "$HOME_OUTPUT" && [ "$(rig_pixel before 720 450)" = "$APP_COLOUR" ]' 10 ||
  fail "$(rig_pixel before 720 450)" "$APP_COLOUR" "the app covers the screen"
rig_type "a"
expect_typed "$APP_TEXT" "a" "the app has the keyboard to start with"

# ------------------------------------------------ Super over the full-screen app
rig_key super
expect_line "Super, full-screen app in front: the keyboard is in the Ask Plutos line"
covered() { # X Y: the home is drawn there, not the app
  rig_shot_output held "$HOME_OUTPUT" && [ "$(rig_pixel held "$1" "$2")" != "$APP_COLOUR" ]
}
rig_wait 'covered 720 450' 10 || fail "$(rig_pixel held 720 450)" "not $APP_COLOUR" "the home is up over the app"
rig_wait 'covered 720 4' 10 || fail "$(rig_pixel held 720 4)" "not $APP_COLOUR" "over the whole screen, the top edge too"
rig_type "q"
rig_wait '[ "$(composer)" = "focused|q" ]' 10 || fail "$(composer)" "focused|q" "typing goes in the line"
rig_assert_eq "$(typed "$APP_TEXT")" "a" "and not to the app"

rig_key Escape
expect_line_let_go "Esc puts the home back"
rig_wait 'rig_shot_output after "$HOME_OUTPUT" && [ "$(rig_pixel after 720 450)" = "$APP_COLOUR" ]' 10 ||
  fail "$(rig_pixel after 720 450)" "$APP_COLOUR" "the app is in sight again"
rig_type "b"
expect_typed "$APP_TEXT" "ab" "after Esc the app has the keyboard again"

# ------------------------------------------------ a second tap
rig_key super
expect_line "Super again"
rig_key super
expect_line_let_go "a second tap puts it back"
rig_type "c"
expect_typed "$APP_TEXT" "abc" "after a second tap the app has the keyboard again"

rig_log "t_home_fullscreen: ok"
