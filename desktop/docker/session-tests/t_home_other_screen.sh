#!/usr/bin/env bash
# Session test (issues #755 and #757): two screens. With the home up over
# the windows on its screen (a Super tap, ADR-0066), the pointer going over
# to the other screen puts the home back, and a click there lands on the
# window under the pointer, which gets the keyboard, as any click does:
# - a normal app and a full-screen app on the other screen (a click there
#   without the home up is checked first: it brings the app in front of
#   another window);
# - two apps side by side on the other screen: the one clicked, not the one
#   in front there;
# - a nudge doesn't put the home back: neither a pointer resting at the
#   edge and nudged over it, nor one that was on the other screen already
#   when Super was tapped.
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
cargo build -q --manifest-path desktop/Cargo.toml --locked -p rig-probe --bin rig-click --bin rig-pointer
CLICK="$PWD/desktop/target/debug/rig-click"
POINTER="$PWD/desktop/target/debug/rig-pointer"
# The other screen.
OTHER=HEADLESS-1
if [ "$HOME_OUTPUT" = HEADLESS-1 ]; then
  OTHER=HEADLESS-2
fi
# Places in the layout, wherever the shell put the screens:
#   layout                 "WIDTH HEIGHT" of the whole layout
#   point_on OUTPUT FX FY  "X Y" at that fraction of the screen's size
#   edge_points            "X_IN X_OUT Y": 3 points inside the home's screen
#                          at the edge the other screen touches, 5 points
#                          inside the other screen, half way down
screens() {
  wlr-randr --json | python3 -c '
import json, sys
outs = [o for o in json.load(sys.stdin) if o.get("enabled", True)]
def size(o):
    m = [m for m in o["modes"] if m.get("current")][0]
    s = o.get("scale", 1) or 1
    return int(m["width"] / s), int(m["height"] / s)
def rect(name):
    o = [o for o in outs if o["name"] == name][0]
    return (o["position"]["x"], o["position"]["y"]) + size(o)
what = sys.argv[1]
if what == "layout":
    print(max(x["position"]["x"] + size(x)[0] for x in outs), max(x["position"]["y"] + size(x)[1] for x in outs))
elif what == "point":
    x, y, w, h = rect(sys.argv[2])
    print(x + int(w * float(sys.argv[3])), y + int(h * float(sys.argv[4])))
else:
    hx, hy, hw, hh = rect(sys.argv[2])
    ox, oy, ow, oh = rect(sys.argv[3])
    if ox >= hx + hw:
        print(hx + hw - 3, ox + 5, hy + hh // 2)
    else:
        print(hx + 3, ox + ow - 5, hy + hh // 2)
' "$@"
}
layout() { screens layout; }
point_on() { screens point "$@"; }
edge_points() { screens edge "$HOME_OUTPUT" "$OTHER"; }
# rig-pointer over the whole layout.
hand() {
  # shellcheck disable=SC2046 # two numbers
  "$POINTER" layout $(layout) "$@"
}
# A click in the middle of the other screen (rig-click: "X Y WIDTH HEIGHT").
click_other() {
  # shellcheck disable=SC2046 # four numbers
  "$CLICK" $(point_on "$OTHER" 0.5 0.5) $(layout)
}
on_other() { # TITLE
  shell_json "[t['outputs'] for t in s['toplevels'] if t['title'] == '$1']" | grep -q "$OTHER"
}
to_other() { # TITLE: the app in front goes to the other screen
  if ! on_other "$1"; then
    rig_window_to "$OTHER"
  fi
  rig_wait 'on_other "'"$1"'"' 10 || fail "$(shell_json 's["toplevels"]')" "on $OTHER" "$1 is on the other screen"
  sleep 0.5
}
# A hand going from the middle of the home's screen over to the other
# screen, at FX of its width half way down, and clicking there. One run of
# rig-pointer, which starts each run at 0,0.
go_over() { # FX
  # shellcheck disable=SC2046 # four numbers
  hand to $(point_on "$HOME_OUTPUT" 0.5 0.5) glide $(point_on "$OTHER" "$1" 0.5) click
}
home_up() { # WHAT: the pointer on the home's screen, then Super
  # shellcheck disable=SC2046 # two numbers
  hand to $(point_on "$HOME_OUTPUT" 0.5 0.5)
  rig_key super
  expect_line "Super: the keyboard is in the Ask Plutos line ($1)"
  sleep 0.5
}

for kind in normal fullscreen; do
  APP_TEXT="$RIG_RUNTIME/$kind.txt"
  args=(--record "$APP_TEXT" "Other $kind")
  [ "$kind" = fullscreen ] && args=(--fullscreen "${args[@]}")
  rig_spawn python3 "$TESTAPP" "${args[@]}" >"$RIG_OUT/testapp-$kind.log" 2>&1
  pid="$RIG_LAST_PID"
  expect_front "Other $kind" "the $kind app is in front"
  to_other "Other $kind"
  # Another window in front, on the home's screen: the click is seen to land.
  rig_spawn python3 "$TESTAPP" "Decoy $kind" >"$RIG_OUT/testapp-decoy-$kind.log" 2>&1
  decoy="$RIG_LAST_PID"
  expect_front "Decoy $kind" "another window is in front"
  rig_window_to "$HOME_OUTPUT"
  sleep 0.5
  click_other
  expect_front "Other $kind" "a click on the $kind app on the other screen puts it in front"
  rig_type "a"
  expect_typed "$APP_TEXT" "a" "a click into the $kind app on the other screen gives it the keyboard"

  home_up "$kind app on the other screen"
  rig_type "q"
  rig_wait '[ "$(composer)" = "focused|q" ]' 10 || fail "$(composer)" "focused|q" "typing goes in the line"
  rig_key ctrl+a
  rig_key BackSpace
  go_over 0.5
  expect_line_let_go "the pointer going over to the $kind app on the other screen puts the home back"
  rig_type "c"
  expect_typed "$APP_TEXT" "ac" "and the $kind app clicked has the keyboard"
  kill "$pid" "$decoy"
  rig_wait '[ "$(shell_json "len(s[\"toplevels\"])")" = 0 ]' 10 || fail "$(front)" "[]" "the $kind app closed"
done

# ---------------- two windows side by side on the other screen (#757)
LEFT_TEXT="$RIG_RUNTIME/left.txt"
RIGHT_TEXT="$RIG_RUNTIME/right.txt"
for side in Left Right; do
  rig_spawn python3 "$TESTAPP" --record "$RIG_RUNTIME/${side,,}.txt" "$side" >"$RIG_OUT/testapp-${side,,}.log" 2>&1
  expect_front "$side" "the ${side,,} app is in front"
  to_other "$side"
  rig_key "super+$side"
  sleep 0.5
done
# Right was last in front there; the click is on Left.
expect_front "Right" "the right app is in front"
home_up "two apps on the other screen"
go_over 0.25
expect_line_let_go "the pointer going over to the other screen puts the home back"
expect_front "Left" "the app clicked comes in front, not the one in front there"
rig_type "l"
expect_typed "$LEFT_TEXT" "l" "and the app clicked has the keyboard"
rig_assert_eq "$(typed "$RIGHT_TEXT")" "" "and the one in front there doesn't"

# ---------------- nudges leave the home up
read -r X_IN X_OUT Y <<<"$(edge_points)"
# Resting at the edge, nudged 8 points over it.
hand to "$X_IN" "$Y"
rig_key super
expect_line "Super, the pointer resting at the edge"
hand to "$X_OUT" "$Y"
sleep 1
expect_line "a nudge over the edge leaves the home up"
rig_type "n"
rig_wait '[ "$(composer)" = "focused|n" ]' 10 || fail "$(composer)" "focused|n" "typing still goes in the line after a nudge"
rig_key ctrl+a
rig_key BackSpace
rig_key Escape
expect_line_let_go "Esc puts the home back"
# Already on the other screen when Super is tapped, then nudged there.
# shellcheck disable=SC2046 # two numbers
hand to $(point_on "$OTHER" 0.75 0.5)
rig_key super
expect_line "Super, the pointer on the other screen"
# shellcheck disable=SC2046 # two numbers
hand to $(point_on "$OTHER" 0.754 0.505)
sleep 1
expect_line "a nudge on the other screen leaves the home up"
rig_type "m"
rig_wait '[ "$(composer)" = "focused|m" ]' 10 || fail "$(composer)" "focused|m" "typing still goes in the line"
rig_assert_eq "$(typed "$LEFT_TEXT")$(typed "$RIGHT_TEXT")" "l" "and in neither app"
rig_key ctrl+a
rig_key BackSpace
rig_key Escape
expect_line_let_go "Esc puts the home back"

rig_log "t_home_other_screen: ok"
