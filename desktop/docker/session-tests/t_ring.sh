#!/usr/bin/env bash
# Session test: the card when something rings,
# with the real pikko-ringer. Its sound is the rig's stand-ins.
# - It is over a full-screen window and doesn't take the keyboard: what is typed goes on into the
#   window. Super+P puts the keyboard on it, Esc gives it back and stops nothing; Super+P, Enter
#   stops it.
# - The assistant can't press it (it is among the protected rectangles), and no other surface of
#   the shell may answer for it.
# - Focus doesn't hold it back. While presenting it is there without the name.
# - A locked screen has no card (pikko-lock shows what rings itself). Unlocked, it is back, and the
#   restart toast, which has the same place, waits for it.
# - It goes below the assistant's bar, and on a small screen the banners go below it: those that
#   come while it is there, and those there already. When it goes they go back up.
# - What was missed stays until OK.
# - It goes when the ringer dies and is back when the ringer is. A page whose web process died is
#   made again with what rings, and what is typed goes into the window again.
# - A name that comes after its ringer went is dropped: the next ringer numbers its rings from 1
#   again, and its ring 1 has a name of its own.
# - The ringer hears from the shell about 12 or 24 hours, the battery and the lid, and a new
#   ringer hears it again. The rig's only screen isn't a laptop's own: plugged in, closing the lid
#   does nothing (design 9.2.12), so the lid is checked on battery.
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../rig/ringer.sh
. desktop/docker/rig/ringer.sh
# shellcheck source=shell.sh
. desktop/docker/session-tests/shell.sh
# shellcheck source=../cc-tests/cc_lib.sh
. desktop/docker/cc-tests/cc_lib.sh
trap rig_down EXIT

shell_build
ringer_build
cargo build -q --manifest-path desktop/Cargo.toml --locked -p pikko-shell --bin pikko-shellctl
SHELLCTL="$PWD/desktop/target/debug/pikko-shellctl"

# labwc with the shipped keys; their pikko-shellctl is the one just built.
LABWC_DIR="$(mktemp -d /tmp/pikko-labwc.XXXXXX)"
cp -R desktop/session/data/labwc/. "$LABWC_DIR/"
sed -i "s#command=\"/usr/bin/pikko-shellctl #command=\"$SHELLCTL #" "$LABWC_DIR/rc.xml" "$LABWC_DIR/menu.xml"
rig_up --labwc-config "$LABWC_DIR"
export XDG_DATA_HOME="$RIG_RUNTIME/data"
CLOCK="$XDG_DATA_HOME/pikko/clock"
rm -f "$RIG_OUT"/wpctl.* "$RIG_OUT"/pw-play.*

laptop_start
ringer_start
export PIKKO_TEST_REBOOT_REQUIRED="$RIG_RUNTIME/reboot-required"
shell_start

ring_windows() { shell_json 'sum(x["kind"] == "ringing" and x["visible"] for x in s["surfaces"])'; }
# What the shell's own accessibility tree says, as "role:name" and "role:text" lines.
shell_names() {
  rig_atspi_dump | python3 -c '
import json, sys

def walk(n, inside):
    inside = inside or (n["role"] == "application" and "pikko" in n["name"].lower())
    if inside:
        yield from (n["role"] + ":" + n[k] for k in ("name", "text") if n[k])
    for c in n.get("children", []):
        yield from walk(c, inside)

print("\n".join(walk(json.load(sys.stdin), False)))'
}
card_says() { [ "$(ring_windows)" = 1 ] && shell_names | grep -qF -- "$1"; }
expect_card() { # TEXT WHAT
  rig_wait "card_says $(printf %q "$1")" 15 || {
    tail -20 "$RIG_OUT/shell.log" >&2
    shell_names >&2 || true
    rig_assert_eq "$(ring_windows) card(s)" "a card with $1" "$2"
  }
}
expect_no_card() { # WHAT
  rig_wait '[ "$(ring_windows)" = 0 ]' 10 || rig_assert_eq "$(ring_windows)" 0 "$1"
}
hold() { # REASON true|false
  gdbus call --session -d org.pikkoos.Shell -o /org/pikkoos/ShellTest1 \
    -m org.pikkoos.ShellTest1.SetHold "$1" "$2" >/dev/null
}
typed() { cat "$RIG_OUT/typed.txt" 2>/dev/null || true; }
expect_typed() { # TEXT WHAT
  rig_wait "[ \"\$(typed)\" = $(printf %q "$1") ]" 5 || rig_assert_eq "$(typed)" "$1" "$2"
}

rig_assert_eq "$(ring_windows)" 0 "no card while nothing rings"

# ------------------------------------------------- over a full-screen window
rig_spawn python3 desktop/docker/rig/testapp.py --fullscreen --record "$RIG_OUT/typed.txt" "A film" \
  >"$RIG_OUT/testapp.log" 2>&1
rig_wait 'rig_shot film && [ "$(rig_pixel film 100 2)" = "#13579B" ]' 20 ||
  rig_assert_eq "$(rig_pixel film 100 2)" "#13579B" "a window over the whole screen"
rig_type "one"
expect_typed "one" "the window has the keyboard"

tell StartTimer 1 Rice
expect_card Rice "a timer rings, with its name"
shell_names | grep -q 'Rice\. Press Super and P to answer\.' || rig_assert_eq "$(shell_names)" "how to answer" "a screen reader is told"
rig_type " two"
expect_typed "one two" "the window still has the keyboard"

rect() { shell_json 'next((" ".join(str(round(n)) for n in p["rect"]) for p in s["protected"] if p["surface"] == "ringing"), "")'; }
rig_wait '[ -n "$(rect)" ]' 5 || rig_assert_eq "$(shell_json 's["protected"]')" "the card" "the assistant can't press it"
read -r x y w h < <(rect)
rig_assert_eq "$(shell_json '[p["what"] for p in s["protected"] if p["surface"] == "ringing"]') $h $y" "['card'] 52 44" "where the card is"
middle=$((2 * x + w - 1440))
[ "${middle#-}" -le 4 ] || rig_assert_eq "from $x, $w wide" "in the middle of 1440" "where the card is"
rig_shot ring
rig_assert_eq "$(rig_pixel ring $((x + w / 2)) $((y + 6)))" "#FFFFFF" "it is over the full-screen window"
rig_assert_eq "$(rig_pixel ring $((x + w / 2)) $((y + h + 120)))" "#13579B" "which is still there below it"
[ "$(rig_pixel ring $((x + w / 2)) $((y + h + 20)))" != "#13579B" ] || rig_assert_eq "nothing" "the card's shadow" "just below it"

answer='{"id":1,"body":{"call":"ringer_answer","args":{"id":'$(ring_id)',"answer":"stop"}}}'
for who in menu_bar banners dialog; do
  rig_assert_eq "$(json_get "$(shell_call_as "$who" "$answer")" 'j["err"] is not None')" True "$who may not answer"
done
rig_assert_eq "$(ringing)" 1 "it still rings"

# ------------------------------------------------- with keys only
rig_key super+p
sleep 0.5
rig_type "x" # goes to the card, which has no use for it
rig_key Escape
sleep 0.5
rig_assert_eq "$(ringing) $(ring_windows)" "1 1" "Esc stops nothing"
rig_type " three"
expect_typed "one two three" "Esc gives the keyboard back"
rig_key super+p
sleep 0.5
rig_key Return
rig_wait '[ "$(ringing)" = 0 ]' 5 || rig_assert_eq "$(ringing)" 0 "Super+P, then Enter, stops it"
expect_no_card "nothing rings any more"
rig_type " four"
expect_typed "one two three four" "and the window has the keyboard again"

# ------------------------------------------------- others looking at the screen
hold Focus true
hold Presenting true
tell StartTimer 1 Rice
expect_card "1 second timer" "Focus and presenting don't hold it back"
! shell_names | grep -q Rice || rig_assert_eq "Rice" "no name" "what others may see while presenting"
hold Presenting false
expect_card Rice "the name is back after it"
hold Focus false

# ------------------------------------------------- a locked screen
hold Locked true
expect_no_card "a locked screen has no card"
rig_assert_eq "$(ringing)" 1 "it rings on"
has_toast() { [ "$(shell_json 'sum(x["kind"] == "restart_toast" and x["visible"] for x in s["surfaces"])')" = 1 ]; }
touch "$PIKKO_TEST_REBOOT_REQUIRED"
hold Locked false
expect_card Rice "unlocked, the card is back"
sleep 1
! has_toast || rig_assert_eq "the restart toast too" "only the card" "what has its place waits"
tell Answer "$(ring_id)" stop
rig_wait has_toast 15 || rig_assert_eq "nothing" "the restart toast" "it comes after the card"
tell StartTimer 1 Rice
expect_card Rice "another timer"
rig_wait '! has_toast' 5 || rig_assert_eq "the restart toast too" "only the card" "and goes for the next one"
rm "$PIKKO_TEST_REBOOT_REQUIRED"

# ------------------------------------------------- the assistant's bar
top() { rect | cut -d" " -f2; }
expect_top() { # PIXELS WHAT
  rig_wait "[ \"\$(top)\" = $1 ]" 10 || rig_assert_eq "$(top) from the top" "$1" "$2"
}
cc_pair_setup
expect_top 44 "the card's place"
cc_call Bar working "Opening Files" >/dev/null
expect_top 84 "below the assistant's bar"
rig_shot bars
cc_call Bar hidden "" >/dev/null
sleep 1
expect_top 84 "it doesn't move from under a click when the bar goes"
hold Locked true
expect_no_card "locked again"
cc_call Bar working "Opening Files" >/dev/null
hold Locked false
expect_card Rice "unlocked while the assistant works"
expect_top 84 "below its bar from the start"
cc_call Bar hidden "" >/dev/null

# ------------------------------------------------- what dies and comes back
ringer_end KILL
expect_no_card "nobody rings"
ringer_start
expect_card Rice "a new ringer rings on"
rig_key super+p
sleep 0.5
kill -KILL "$(shell_json 's["web_process_pids"][0]')"
sleep 1
expect_card Rice "a new page shows what rings"
rig_type " five"
expect_typed "one two three four five" "and the window has the keyboard, which the dead page had"
tell Answer "$(ring_id)" stop
expect_no_card "stopped elsewhere"

# ------------------------------------------------- missed
ringer_end TERM
python3 - "$CLOCK/clock.json" <<'PY'
import datetime
import json
import sys

# An alarm an hour ago, while the computer was off.
then = datetime.datetime.now() - datetime.timedelta(hours=1)
set_at = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(hours=9)
path = sys.argv[1]
book = json.load(open(path))
book["next_id"] = max(book["next_id"], 78)
book["alarms"] = [{
    "id": 77, "hour": then.hour, "minute": then.minute, "days": 0, "date": then.date().isoformat(),
    "name": "Yoga", "on": True, "done": False, "after": set_at.isoformat(), "snoozed": None,
}]
json.dump(book, open(path, "w"))
PY
ringer_start
rig_wait '[ "$(missed)" != "[]" ]' 5 || rig_assert_eq "$(ringer State)" "a missed alarm" "an alarm while it was off"
expect_card "didn't ring. The computer was asleep or off." "what was missed is said"
rig_shot missed
rig_key super+p
sleep 0.5
rig_key Return
rig_wait '[ "$(missed)" = "[]" ]' 5 || rig_assert_eq "$(missed)" "[]" "OK takes it away"
expect_no_card "OK closes the card"

# ------------------------------------------------- a name from a ringer that went
# A stand-in (rig/ringer_twice.py) goes while the card asks for ring 1's name, and answers a second
# later. Then it is the next ringer, whose ring 1 is another timer with a name of its own.
ringer_end TERM
rig_wait '! rig_bus_has session org.pikkoos.Ringer1' 5 || rig_assert_eq "a ringer" "none" "the ringer ends"
TWICE_LOG="$RIG_OUT/ringer-twice.log"
rm -f "$TWICE_LOG"
rig_spawn python3 desktop/docker/rig/ringer_twice.py "$TWICE_LOG" >"$RIG_OUT/ringer-twice.out" 2>&1
twice="$RIG_LAST_PID"
expect_card "Feed the cat" "the next ringer's ring 1 has its own name"
grep -qx "answered Wake up" "$TWICE_LOG" ||
  rig_assert_eq "$(tr '\n' ' ' <"$TWICE_LOG")" "... answered Wake up ..." "the first name came after its ringer went"
kill "$twice"
wait "$twice" 2>/dev/null || true
expect_no_card "the stand-in is gone"
ringer_start

# ------------------------------------------------- a small screen
wlr-randr --output HEADLESS-1 --custom-mode 1000x700
# Where the first banner begins, from the top of the screen.
banner_top() { shell_json 'next((str(round(p["rect"][1])) for p in s["protected"] if p["surface"] == "banners"), "")'; }
# A notification that stays until it is closed: its id.
note() { notify-send -p -t 0 "$@"; }
unnote() { # ID
  gdbus call --session -d org.freedesktop.Notifications -o /org/freedesktop/Notifications \
    -m org.freedesktop.Notifications.CloseNotification "$1" >/dev/null
  rig_wait '[ -z "$(banner_top)" ]' 5 || rig_assert_eq "$(banner_top)" "" "the banner closes"
}
# Its colour where Stop is: the button's blue when no banner lies over it.
at_stop() { # SHOT
  rig_shot "$1" && rig_pixel "$1" $((x + w - 14)) $((y + h / 2))
}

# A banner there first goes below the card, and back up when the card goes.
note_id="$(note "Post" "A parcel is at the door.")"
rig_wait '[ -n "$(banner_top)" ]' 10 || rig_assert_eq "$(shell_names)" "a banner" "a notification first"
sleep 1 # its way in is over: it is where it rests
alone="$(banner_top)"
tell StartTimer 1 Rice
expect_card Rice "a timer on a small screen"
rig_wait '[ -n "$(rect)" ]' 5 || rig_assert_eq "nowhere" "somewhere" "where the card is"
sleep 1
read -r x y w h < <(rect)
rig_wait "[ \"\$(banner_top)\" -ge $((y + h)) ]" 5 ||
  rig_assert_eq "$(banner_top) from the top" "$((y + h)) or more" "a banner that was there goes below the card"
rig_wait '[ "$(at_stop small-first)" = "#1F4FC4" ]' 5 ||
  rig_assert_eq "$(at_stop small-first)" "#1F4FC4" "the banner doesn't cover Stop"
tell Answer "$(ring_id)" stop
expect_no_card "answered"
rig_wait "[ \"\$(banner_top)\" = $alone ]" 5 ||
  rig_assert_eq "$(banner_top) from the top" "$alone" "the banner goes back up when the card goes"
unnote "$note_id"

# A banner that comes while the card is there opens below it, and goes back up after it too.
tell StartTimer 1 Rice
expect_card Rice "another timer on a small screen"
rig_wait '[ -n "$(rect)" ]' 5 || rig_assert_eq "nowhere" "somewhere" "where the card is"
note_id="$(note "Dinner" "It is nearly ready.")"
rig_wait 'shell_names | grep -q "It is nearly ready"' 10 || rig_assert_eq "$(shell_names)" "a banner" "a notification meanwhile"
sleep 0.5
read -r x y w h < <(rect)
rig_shot small
rig_assert_eq "$(rig_pixel small $((x + w - 14)) $((y + h / 2)))" "#1F4FC4" "the banner doesn't cover Stop"
tell Answer "$(ring_id)" stop
expect_no_card "answered"
rig_wait "[ \"\$(banner_top)\" = $alone ]" 5 ||
  rig_assert_eq "$(banner_top) from the top" "$alone" "the banner goes back up when the card goes"
unnote "$note_id"
wlr-randr --output HEADLESS-1 --custom-mode 1440x900

# ------------------------------------------------- what the ringer hears about this computer
read -r hour minute < <(date -d '+3 hours' '+%-H %-M')
tell SetAlarm "{\"hour\":$hour,\"minute\":$minute,\"days\":127}"
sentence() { ringer State | json 'v["sentence"]["text"]'; }
expect_sentence() { # PATTERN WHAT
  rig_wait "sentence | grep -qE $(printf %q "$1")" 10 || rig_assert_eq "$(sentence)" "$1" "$2"
}
# On battery, where the screen doesn't hold the lid open. "Sleep after" is off there for now, or
# the sentence would be about the battery.
gsettings set org.pikkoos.power sleep-battery-minutes 0
laptop_set OnBattery true
expect_sentence 'Keep the lid open\.$' "closing the lid makes this computer sleep"
laptop_set OnBattery false
expect_sentence '^Next alarm in [^.]+\.$' "plugged in, with another screen, closing it does nothing"
laptop_set OnBattery true
expect_sentence 'lid open\.$' "unplugged, it sleeps"
ringer_end TERM
ringer_start
expect_sentence 'lid open\.$' "a new ringer is told"
gsettings set org.pikkoos.power lid-close-action nothing
rig_wait '! sentence | grep -q lid' 10 || rig_assert_eq "$(sentence)" "nothing about the lid" "closing it does nothing"
gsettings set org.pikkoos.power lid-close-action sleep
expect_sentence 'lid open\.$' "it sleeps again"
gsettings set org.gnome.desktop.interface clock-format 12h
gsettings set org.pikkoos.power sleep-battery-minutes 10
expect_sentence '^Plug this computer in, or it may be asleep at [0-9]+:[0-9]{2} [AP]M\.$' "on battery, in 12 hours"
echo "ring ok"
