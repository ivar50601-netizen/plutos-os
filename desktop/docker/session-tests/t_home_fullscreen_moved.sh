#!/usr/bin/env bash
# Session test (issue #754, two screens): a Super tap brings the home up
# over a full-screen app on the home's screen (ADR-0066), with the keyboard
# in the "Ask Plutos" line and nothing typed into the app, and Esc puts it
# back: for an app that opened full screen on the home's screen, and for one
# that opened full screen on the other screen and was moved to the home's
# screen (Super+Ctrl+F<n>). From QA's cases. Then an app on the home's
# screen that goes full screen while the home is up: the home stays up over
# it, with the keyboard.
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

home_held_up 2
OTHER=HEADLESS-1
if [ "$HOME_OUTPUT" = HEADLESS-1 ]; then
  OTHER=HEADLESS-2
fi
APP_COLOUR="#13579B"
# The middle of the home's screen, on its own shot.
home_pixel() { rig_shot_output home-screen "$HOME_OUTPUT" >/dev/null 2>&1 && rig_pixel home-screen 720 450; }
on_screen() { # TITLE OUTPUT
  shell_json "[t['outputs'] for t in s['toplevels'] if t['title'] == '$1']" | grep -q "$2"
}
windows() { shell_json '[(t["title"], t["activated"], t["fullscreen"], t["outputs"]) for t in s["toplevels"]]'; }

case_on() { # NAME, then how the app gets to the home's screen: moved | opened
  local name="$1" how="$2" text pid
  text="$RIG_RUNTIME/$name.txt"
  rig_spawn python3 "$TESTAPP" --fullscreen --record "$text" "$name" >"$RIG_OUT/testapp-$name.log" 2>&1
  pid="$RIG_LAST_PID"
  expect_front "$name" "the $name app is in front"
  if [ "$how" = moved ]; then
    if ! on_screen "$name" "$OTHER"; then
      rig_window_to "$OTHER"
    fi
    rig_wait 'on_screen "'"$name"'" "$OTHER"' 10 || fail "$(windows)" "on $OTHER" "the $name app is on the other screen"
    sleep 0.5
    rig_window_to "$HOME_OUTPUT"
  elif ! on_screen "$name" "$HOME_OUTPUT"; then
    rig_window_to "$HOME_OUTPUT"
  fi
  rig_wait 'on_screen "'"$name"'" "$HOME_OUTPUT"' 10 || fail "$(windows)" "on $HOME_OUTPUT" "the $name app is on the home's screen"
  rig_wait '[ "$(home_pixel)" = "$APP_COLOUR" ]' 10 || fail "$(home_pixel)" "$APP_COLOUR" "the $name app covers the home's screen"
  rig_log "$name before Super: $(windows)"
  rig_key super
  expect_line "Super, $name full screen on the home's screen: the keyboard is in the Ask Plutos line"
  rig_wait '[ "$(home_pixel)" != "$APP_COLOUR" ]' 10 || fail "$(home_pixel)" "not $APP_COLOUR" "the home is up over the $name app"
  rig_type "q"
  rig_wait '[ "$(composer)" = "focused|q" ]' 10 || fail "$(composer) app: $(typed "$text")" "focused|q" "typing goes in the line ($name)"
  rig_assert_eq "$(typed "$text")" "" "and not in the $name app"
  rig_key ctrl+a
  rig_key BackSpace
  rig_key Escape
  expect_line_let_go "Esc puts the home back ($name)"
  rig_wait '[ "$(home_pixel)" = "$APP_COLOUR" ]' 10 || fail "$(home_pixel)" "$APP_COLOUR" "the $name app is seen again"
  kill "$pid"
  rig_wait '[ "$(shell_json "len(s[\"toplevels\"])")" = 0 ]' 10 || fail "$(windows)" "[]" "the $name app closed"
  sleep 0.5
}

case_on Opened opened
case_on Moved moved

# ---------------- going full screen while the home is up
TEXT="$RIG_RUNTIME/goes.txt"
rig_spawn python3 "$TESTAPP" --fullscreen-on-usr1 --record "$TEXT" "Goes" >"$RIG_OUT/testapp-goes.log" 2>&1
pid="$RIG_LAST_PID"
expect_front "Goes" "the app is in front"
if ! on_screen Goes "$HOME_OUTPUT"; then
  rig_window_to "$HOME_OUTPUT"
fi
rig_wait 'on_screen Goes "$HOME_OUTPUT"' 10 || fail "$(windows)" "on $HOME_OUTPUT" "the app is on the home's screen"
rig_key super
expect_line "Super over the app"
kill -USR1 "$pid"
rig_wait '[ "$(shell_json "[t[\"fullscreen\"] for t in s[\"toplevels\"]]")" = "[True]" ]' 10 ||
  fail "$(windows)" "full screen" "the app goes full screen"
sleep 1
rig_wait '[ "$(home_pixel)" != "$APP_COLOUR" ]' 10 || fail "$(home_pixel)" "not $APP_COLOUR" "the home stays up over the app gone full screen"
rig_type "q"
rig_wait '[ "$(composer)" = "focused|q" ]' 10 || fail "$(composer) app: $(typed "$TEXT")" "focused|q" "typing goes in the line (app gone full screen)"
rig_assert_eq "$(typed "$TEXT")" "" "and not in the app"
rig_key ctrl+a
rig_key BackSpace
rig_key Escape
expect_line_let_go "Esc puts the home back (app gone full screen)"
rig_wait '[ "$(home_pixel)" = "$APP_COLOUR" ]' 10 || fail "$(home_pixel)" "$APP_COLOUR" "the app is seen again"
kill "$pid"

rig_log "t_home_fullscreen_moved: ok"
