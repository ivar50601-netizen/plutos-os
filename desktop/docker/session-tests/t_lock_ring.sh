#!/usr/bin/env bash
# Session test: the lock screen while something rings,
# with the real pikko-ringer. Its sound is the
# rig's stand-ins.
#   desktop/docker/rig-run.sh desktop/docker/session-tests/run.sh t_lock_ring
# - The screen turns blue, also when it is locked while something rings already, and when the
#   ringer is slow to answer. The page says what it is and when, and never its name. The password
#   field, which the page doesn't draw, is white and round.
# - The password field keeps the keyboard. Tab reaches Stop, Enter stops it, and the keyboard is
#   back in the password field.
# - What was missed is a quiet card, and the screen stays dark.
# - A ringer that dies takes nothing with it, and what rings is back with the next one. A page that
#   dies gives the keyboard back to the password field, and the next one works as before.
# - With larger text the password field is where the page has it. With less motion nothing rises.
# - The password works while it rings, and what rings goes on after it.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -uo pipefail
cd "$(dirname "$0")/../../.." || exit 2
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../rig/ringer.sh
. desktop/docker/rig/ringer.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=lock.sh
. desktop/docker/session-tests/lock.sh
trap rig_down EXIT

# The quiet lock screen is --ground: the blue look's near black, no longer the old ink. While
# something rings it is --brand.
INK="#0E1116"
BLUE="#1F4FC4"

lock_build || exit 1
ringer_build || exit 1
lock_passphrase
rm -f /etc/pikko-test/slow
lock_rig_up
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*
ringer_start

page_says() { [[ "$(lock_json 's["dom_text"]')" == *"$1"* ]]; }
ground_is() { rig_shot ground && [ "$(rig_pixel ground 5 5)" = "$1" ]; }
expect_ground() { # COLOUR WHAT
  rig_wait "ground_is '$1'" 10 || {
    cat "$LOCK_LOG" >&2
    rig_assert_eq "$(rig_pixel ground 5 5)" "$1" "$2"
  }
}
expect_page() { # TEXT WHAT
  rig_wait "page_says $(printf %q "$1")" 10 || rig_assert_eq "$(lock_json 's["dom_text"]')" "$1" "$2"
}
expect_password() { # WHAT
  rig_wait '[ "$(lock_atspi focused)" = yes ]' 5 || rig_assert_eq "the keyboard is elsewhere" "in the password field" "$1"
}

rings() { # WHAT: a timer that rings now
  tell StartTimer 1 Rice
  rig_wait '[ "$(ringing)" = 1 ]' 5 || rig_assert_eq "$(ringing)" 1 "$1"
}

# --- something rings already when the screen is locked
rings "a timer"
for n in 1 2 3 4 5; do
  lock_start
  lock_wait_covered
  expect_ground "$BLUE" "lock $n shows what rings already"
  lock_type_and_enter "$PASSPHRASE"
  lock_wait_exit 20 || rig_assert_eq "$?" 0 "lock $n ends"
done
tell Answer "$(ring_id)" stop

# --- and the ringer is slow to answer
rings "another timer"
kill -STOP "$RINGER_PID"
lock_start
lock_wait_covered
sleep 3
kill -CONT "$RINGER_PID"
expect_ground "$BLUE" "it is asked again"
tell Answer "$(ring_id)" stop

expect_ground "$INK" "a quiet lock screen is dark"
expect_password "the keyboard to begin with"

# --- a timer with a name
tell StartTimer 1 Rice
expect_ground "$BLUE" "the screen turns blue"
expect_page "1 second timer" "what rings"
rig_assert_eq "$(page_says Rice && echo shown || echo hidden)" hidden "its name"
expect_password "the keyboard stays in the password field"
rig_shot lock-ringing
# 320 by 48, in the middle of the screen, 472 from the top.
at() { rig_pixel lock-ringing "$1" "$2"; }
rig_assert_eq "$(at 720 496) $(at 563 475) $(at 556 496)" "#FFFFFF $BLUE $BLUE" "the password field, its corner, and beside it"

# --- with keys only
sleep 1
rig_key Tab
rig_wait '[ "$(lock_atspi focused)" = no ]' 5 || rig_assert_eq "in the password field" "on Stop" "Tab"
rig_key Return
rig_wait '[ "$(ringing)" = 0 ]' 5 || {
  rig_shot lock-tab
  rig_assert_eq "$(ringing) ring(s)" "0" "Tab, then Enter, stops it"
}
expect_ground "$INK" "answered, it is dark again"
expect_password "the keyboard is back in the password field"

# --- missed
ringer_end TERM
printf 'nonsense' >"$XDG_DATA_HOME/pikko/clock/clock.json"
ringer_start
expect_page "Your alarms couldn't be read. Please set them again." "the quiet card"
expect_ground "$INK" "nothing rings, so it stays dark"
rig_shot lock-missed
sleep 1
rig_key Tab
rig_wait '[ "$(lock_atspi focused)" = no ]' 5 || rig_assert_eq "in the password field" "on OK" "Tab"
rig_key Return
rig_wait '[ "$(missed)" = "[]" ]' 5 || rig_assert_eq "$(missed)" "[]" "Tab, then Enter, is OK"
rig_wait '! page_says "Your alarms"' 10 || rig_assert_eq "$(lock_json 's["dom_text"]')" "no card" "OK closes it"

# --- a ringer that dies
tell StartTimer 1 Rice
expect_ground "$BLUE" "another timer"
ringer_end KILL
expect_ground "$INK" "nobody rings"
ringer_start
expect_ground "$BLUE" "the next ringer rings on"

# --- a page that dies with the keyboard
web_pid() { lock_json 's["web_process_pids"][0] if s["web_process_pids"] else ""'; }
sleep 1
rig_key Tab
rig_wait '[ "$(lock_atspi focused)" = no ]' 5 || rig_assert_eq "in the password field" "on Stop" "Tab"
was="$(web_pid)"
kill -KILL "$was"
expect_password "the keyboard is back without a page"
new_page() { local now; now="$(web_pid)"; [ -n "$now" ] && [ "$now" != "$was" ]; }
# The window is blue by itself; the white button is the page's.
rig_wait 'new_page && ground_is "$BLUE" && [ "$(rig_pixel ground 600 315)" = "#FFFFFF" ]' 20 ||
  rig_assert_eq "page $(web_pid), $(rig_pixel ground 600 315)" "another than $was, #FFFFFF" "a new page shows what rings"
sleep 1
rig_key Tab
rig_key Return
rig_wait '[ "$(ringing)" = 0 ]' 5 || rig_assert_eq "$(ringing) ring(s)" "0" "Tab, then Enter, stops it on the new page"

# --- the password works meanwhile
rings "one more timer"
lock_type_and_enter "$PASSPHRASE"
lock_wait_exit 20
rig_assert_eq "$?" 0 "the password unlocks while it rings"
rig_assert_eq "$(ringing)" 1 "and it rings on"

# --- larger text and less motion
gsettings set org.gnome.desktop.interface text-scaling-factor 1.5
gsettings set org.gnome.desktop.interface enable-animations false
lock_start
lock_wait_covered
expect_ground "$BLUE" "it still rings"
expect_password "the keyboard with larger text"
rig_shot lock-large
# The page is 960 by 600 now. The field is 480 by 72, 672 from the top; without the scale it would
# be 320 wide, 448 from the top. Its middle is the field's own white: at its left end the grey
# "Password" begins 18 px in (the field's padding, which the text scale leaves alone), so 20 px in
# is the P. At its right end is the eye.
rig_assert_eq "$(rig_pixel lock-large 720 708) $(rig_pixel lock-large 400 470)" "#FFFFFF $BLUE" "the password field with larger text"
# The planet's top is at 340. While it rises it begins 240 lower.
rig_assert_eq "$(rig_pixel lock-large 1060 400)" "#3D6BDB" "the planet stands still with less motion"
lock_type_and_enter "$PASSPHRASE"
lock_wait_exit 20
rig_assert_eq "$?" 0 "the password with larger text"
echo "lock_ring ok"
