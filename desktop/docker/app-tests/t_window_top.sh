#!/usr/bin/env bash
# App test: a window that draws its own top (Clock's; app-host's top.rs).
# - labwc draws nothing around it: the top is white, 40 px and a line, the
#   corners are round, the edge is 1 px, there is a shadow, and nothing dark
#   is left beside the page.
# - The page says which tab is shown (`app_set_tab`); a click or a key on one
#   only tells the page. A window without a top, or a tab that isn't there, is
#   refused in words.
# - The window moves by its top, fills the screen with a double click and
#   gives it back, has the window menu on a right click, resizes by its edges,
#   goes to a side (Super+Left), fills (Super+Up) and goes away (Super+H);
#   then its corners are square.
# - The tabs and the three buttons work with the mouse and the keyboard, and
#   a screen reader gets their names and which tab is chosen. Tab and
#   Shift+Tab go from the page through the top and on into the page. Esc in
#   the top gives the page the keyboard back, and a shortcut pressed there
#   (Ctrl+N) reaches the page.
# - The page is told the system's high contrast (the `contrast` event) when
#   it is ready, again when it is made anew, and when the setting changes.
# - Right to left, the window buttons stay where every window has them.
# - At 360 px, at the least size and with large text (set before the app
#   starts: in the rig nothing tells GTK of a change later) nothing is cut
#   off or lies over anything else; high contrast; the top stays while the
#   page has stopped.
# Every check runs, and the test fails at the end if one of them did. The
# pictures ($RIG_OUT/top-*.png) are there to be looked at.
# Not shown here: touch, as the rig has no virtual touch screen.
# Functions take commands and Python expressions in single quotes on purpose.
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

BAD=0
finish() {
  local rc=$?
  if [ "$rc" != 0 ]; then
    tail -n 20 "$RIG_OUT/app-clock.log" "$RIG_OUT/labwc.log" >&2 || true
  fi
  rig_down
}
trap finish EXIT

is() { # GOT WANT WHAT
  [ "$1" = "$2" ] && return 0
  echo "NOT RIGHT: $3: got '$1', want '$2'" >&2
  BAD=$((BAD + 1))
}

soon() { # CMD WANT WHAT: CMD prints WANT within 5 s
  local got="" i
  for ((i = 0; i < 25; i++)); do
    got="$(eval "$1" 2>/dev/null || true)"
    [ "$got" = "$2" ] && return 0
    sleep 0.2
  done
  is "$got" "$2" "$3"
}

yes() { # WHAT CMD…: CMD succeeds
  local what="$1"
  shift
  if "$@"; then is yes yes "$what"; else is no yes "$what"; fi
}

D="$PWD/desktop/session/data"
export PIKKO_HIDE_AFTER_S=3
shell_build
app_build
cargo build -q --manifest-path desktop/Cargo.toml -p rig-probe --bin rig-pointer
HAND="$PWD/desktop/target/debug/rig-pointer"

T="$(mktemp -d /tmp/pikko-top.XXXXXX)"
export XDG_DATA_HOME="$T/data"
mkdir -p "$XDG_DATA_HOME/applications" "$XDG_DATA_HOME/themes"
cp -R "$D/themes/Pikko" "$XDG_DATA_HOME/themes/"
cat >"$XDG_DATA_HOME/applications/org.pikkoos.Clock.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Clock
Exec=true
EOF

rig_up --labwc-config "$D/labwc"
PIKKO_TEST_NO_MENUBAR=0 shell_start
app_start clock
CLOCK_PID="$APP_PID"

win() { shell_json "[t for t in s['toplevels'] if t['app_id'] == 'org.pikkoos.Clock'][0]['$1']"; }
shows() { app_json "s['windows'][0]['top']$1"; }
heard() { app_json "s['event_counts'].get('tab:$1', 0)"; }
told() { app_json "s['event_counts'].get('contrast', 0)"; }
told_more() { [ "$(told)" -gt "$1" ] && echo yes || echo no; }
count() { app_title | sed 's/^Count //'; }
size() { echo "$W by $H"; }
px() { rig_pixel "top-$1" "$2" "$3"; }

# picture NAME: a screenshot, with the pointer out of the way.
picture() {
  "$HAND" to 1439 899
  sleep 0.6
  rig_shot "top-$1"
}

# window NAME [EDGE]: a picture, and X Y W H of the window in it: what its
# edge (1 px in the colour EDGE, drawn over the shadow) goes round. Only long
# straight runs of that colour count: a letter, the icon or something under
# the shadow is not the edge. Without an edge in the picture that check
# fails, and the window's last place is kept for the next steps.
X=0 Y=32 W=560 H=704
window() {
  local at
  picture "$1"
  at="$(
    python3 - "$RIG_OUT/top-$1.png" "${2:-D9DEE8}" <<'PY'
import re
import sys
from collections import defaultdict

from PIL import Image

BAR = 32  # the menu bar
LONG = 60  # px
im = Image.open(sys.argv[1]).convert("RGB")
width = im.size[0]
data = im.tobytes()
rows, cols = defaultdict(list), defaultdict(list)
for m in re.finditer(b"(?=" + re.escape(bytes.fromhex(sys.argv[2])) + b")", data):
    if m.start() % 3 == 0:
        y, x = divmod(m.start() // 3, width)
        if y >= BAR:
            rows[y].append(x)
            cols[x].append(y)


def runs(lines):
    """(line, first, last) of each run of at least LONG pixels."""
    for at, places in lines.items():
        start = last = None
        for v in [*sorted(places), None]:
            if v is not None and last is not None and v == last + 1:
                last = v
                continue
            if start is not None and last - start + 1 >= LONG:
                yield at, start, last
            start = last = v


across, down = list(runs(rows)), list(runs(cols))
if across and down:
    x0, x1 = min(r[0] for r in down), max(r[0] for r in down)
    y0, y1 = min(r[0] for r in across), max(r[0] for r in across)
    print(x0 + 1, y0 + 1, x1 - x0 - 1, y1 - y0 - 1)
PY
  )" || true
  if [ -n "$at" ]; then
    read -r X Y W H <<<"$at"
  else
    is "no edge" "an edge" "$1: the window has an edge"
  fi
  echo "$1: $W by $H at $X,$Y"
}

# corners NAME: "round" or "square": the outermost pixel of each corner is
# not, or is, as the window beside it.
corners() {
  python3 - "$RIG_OUT/top-$1.png" "$X" "$Y" "$W" "$H" <<'PY'
import sys
from PIL import Image

px = Image.open(sys.argv[1]).convert("RGB").load()
x, y, w, h = map(int, sys.argv[2:])
same = [px[cx, cy] == px[cx + d, cy] for cy in (y, y + h - 1) for cx, d in ((x, 14), (x + w - 1, -14))]
print("square" if all(same) else "mixed" if any(same) else "round")
PY
}

# hand PART STEP…: the pointer goes to the middle of PART (an expression over
# the window's `top`) and does the steps.
hand() {
  local part="$1" x y
  shift
  if read -r x y < <(app_state | python3 -c '
import json, sys
top = json.load(sys.stdin)["windows"][0]["top"]
x, y, w, h = eval(sys.argv[1])
print(int(sys.argv[2]) + x + w // 2, int(sys.argv[3]) + y + h // 2)' "$part" "$X" "$Y"); then
    "$HAND" to "$x" "$y" "$@"
  else
    is "nowhere" "a place" "$part is in the window"
  fi
}

# tidy WHAT: every part of the top is inside the window, and none lies over
# another.
tidy() {
  is "$(app_state | python3 -c '
import json, sys
top = json.load(sys.stdin)["windows"][0]["top"]
width = int(sys.argv[1])
parts = [p for p in [top["icon"], top["name"], *top["tabs"], top["folded"], *top["buttons"]] if p]
parts.sort()
bad = [p for p in parts if p[0] < 0 or p[0] + p[2] > width or p[1] < 0 or p[1] + p[3] > top["page"][1]]
bad += [(a, b) for a, b in zip(parts, parts[1:]) if a[0] + a[2] > b[0]]
print(bad or "tidy")' "$W")" tidy "$1"
}

# a11y EXPR: a Python expression over the nodes `n` a screen reader finds in
# the app: role, name, selected, focused and place (as each counts it).
cat >"$T/a11y.py" <<'PY'
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def walk(acc, depth=0):
    try:
        states = acc.get_state_set()
        here = acc.get_component_iface()
        at = here and Atspi.Component.get_extents(here, Atspi.CoordType.WINDOW)
        yield {
            "role": acc.get_role_name(),
            "name": acc.get_name() or "",
            "shown": states.contains(Atspi.StateType.SHOWING),
            "selected": states.contains(Atspi.StateType.SELECTED),
            "focused": states.contains(Atspi.StateType.FOCUSED),
            "place": at and (at.x, at.y, at.width, at.height),
            "depth": depth,
        }
        if depth < 40:
            for i in range(acc.get_child_count()):
                child = acc.get_child_at_index(i)
                if child is not None:
                    yield from walk(child, depth + 1)
    except GLib.Error:
        pass  # it went while it was read


desktop = Atspi.get_desktop(0)
apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
n = [x for a in apps if a is not None and a.get_name() == "pikko-app" for x in walk(a)]
print(eval(sys.argv[1]))
PY
a11y() { python3 "$T/a11y.py" "$1"; }
# focused: what in the top has the keyboard (the page keeps its own focus).
focused() {
  a11y '[x["name"] for x in n if x["focused"] and x["role"] in ("button", "toggle button", "page tab") and x["name"] != "Add one"]'
}

page_ran() { [[ "$(app_title)" =~ ^Count\ [0-9]+$ ]]; }
rig_wait page_ran 30 || is "$(app_title)" "Count N" "the test page ran"
rig_wait 'win id' 20 || rig_assert_eq "$(shell_json 's["toplevels"]')" "Clock's window" "the desktop has its window"
ID="$(win id)"
soon told 1 "the page is told the contrast once it is ready"

# ------------------------------------------------------------------ the look
window active
is "$(size)" "560 by 704" "Clock's window"
is "$(app_json 's["decorated"]')" True "GTK draws this window's edge"
MID=$((X + W / 2))
GROUND="$(px active $((X + 20)) $((Y + H - 40)))"
for y in 0 2 39; do
  is "$(px active "$((X + 100))" $((Y + y)))" "#FFFFFF" "the top is white in row $y"
done
for x in 0 $((W - 1)); do
  is "$(px active $((X + x)) $((Y + 40)))" "#E8EAEF" "the line below it, at $x"
  is "$(px active $((X + x)) $((Y + 41)))" "$GROUND" "the page below that, at $x"
done
is "$(corners active)" round "the corners"
is "$(px active "$MID" $((Y - 1))) $(px active "$MID" $((Y + H)))" "#D9DEE8 #D9DEE8" "the edge over and under it"
[ "$(px active "$MID" $((Y + H + 20)))" != "#000000" ] || is none "a shadow" "below the window"
is "$(shows '["page"]')" "[0, 41, 560, 663]" "the page's place in the window"
is "$(shows '["tab"]')" 0 "the first tab is the chosen one"
chosen() { # NAME: which tabs have the chosen one's ground in that picture
  app_state | python3 -c '
import json, sys
from PIL import Image
px = Image.open(sys.argv[1]).convert("RGB").load()
x0, y0 = int(sys.argv[2]), int(sys.argv[3])
tabs = json.load(sys.stdin)["windows"][0]["top"]["tabs"]
print([px[x0 + x + 5, y0 + y + h // 2] == (0xF5, 0xF6, 0xF8) for x, y, w, h in tabs])' "$RIG_OUT/top-$1.png" "$X" "$Y"
}
is "$(chosen active)" "[True, False, False]" "and looks it"
tidy "the top at 560 px"
app_json 's["windows"][0]["top"]'

bar_names() {
  rig_atspi_dump | python3 -c '
import json, sys
def walk(n):
    if n["role"] == "heading":
        yield n["name"]
    for c in n.get("children", []):
        yield from walk(c)
print([c for a in json.load(sys.stdin)["children"] if a["name"] == "pikko-shell" for c in walk(a)])'
}
soon 'bar_names' "['Clock']" "the menu bar shows the app's name"

# ------------------------------------------------------- for a screen reader
is "$(a11y '[(x["name"], x["selected"]) for x in n if x["role"] == "page tab"]')" \
  "[('Alarms', True), ('Stopwatch', False), ('World clock', False)]" "the tabs and the chosen one"
yes "every focusable part has a name and a role" python3 desktop/docker/rig/atspi_check.py --app pikko-app \
  --allow-webkit-input --require "page tab:Alarms" --require "page tab:World clock" \
  --require "push button:Minimise" --require "push button:Maximise" --require "push button:Close"
a11y '"\n".join(str((" " * x["depth"], x["role"], x["name"], x["place"])) for x in n)' >"$RIG_OUT/top-a11y.txt"

# ------------------------------------------------------ the tabs by the mouse
hand 'top["tabs"][1]' click
soon 'heard 1' 1 "a click on a tab tells the page"
is "$(shows '["tab"]')" 0 "and changes nothing by itself"
reply="$(app_call_as clock '{"id":1,"body":{"call":"app_set_tab","args":{"tab":1}}}')"
is "$(json_get "$reply" 'j["err"]')" None "the page says it shows it"
is "$(shows '["tab"]')" 1 "and the top marks it"
window stopwatch
is "$(chosen stopwatch)" "[False, True, False]" "so that it can be seen"
is "$(a11y '[x["name"] for x in n if x["role"] == "page tab" and x["selected"]]')" "['Stopwatch']" "and heard"
reply="$(app_call_as clock '{"id":2,"body":{"call":"app_set_tab","args":{"tab":9}}}')"
is "$(json_get "$reply" 'j["err"]')" "This window has no such tab." "a tab that isn't there"
is "$(shows '["tab"]')" 1 "changes nothing"

# ------------------------------------------------------------------ the page
# WebKit gives places from the page's corner, not the window's: the helper
# counts on that (core's atspi/tree.rs).
PART="$(a11y '[x["place"] for x in n if x["name"] == "Add one" and x["role"] == "button"][0]')"
echo "Add one, as a screen reader gets it: $PART"
before="$(count)"
hand "[${PART}[0], 41 + ${PART}[1], ${PART}[2], ${PART}[3]]" click
soon count "$((before + 1))" "a click on the page reaches what is drawn there"

# -------------------------------------------------------------- the keyboard
# When the keyboard leaves the page, WebKit lets go of the part it was on;
# back in the page, Tab starts at its first part.
before="$(count)"
rig_key space
soon count "$((before + 1))" "the keyboard is with the page"
rig_key Tab
soon focused "['Alarms']" "Tab goes on from the page's last part to the top"
picture focus
rig_key Escape
soon focused "[]" "Esc gives the page the keyboard back"
before="$(count)"
rig_key Tab
rig_key space
soon count "$((before + 1))" "and Tab goes through the page from its start"
rig_key Tab
soon focused "['Alarms']" "Tab, to the top again"
before="$(count)"
rig_key ctrl+n
soon count "$((before + 10))" "a shortcut pressed in the top reaches the page"
soon focused "[]" "and the page has the keyboard then"
rig_key Tab
rig_key Tab
soon focused "['Alarms']" "Tab, to the top once more"
before="$(heard 0)"
rig_key space
soon 'heard 0' "$((before + 1))" "a key on a tab tells the page"
rig_key Tab
rig_key Tab
soon focused "['World clock']" "to the last tab"
rig_key Return
soon 'heard 2' 1 "which Enter presses"
rig_key Tab
rig_key Tab
soon focused "['Maximise']" "then the window buttons"
rig_key space
soon 'win maximised' True "which work with the keyboard"
soon focused "['Restore']" "and say what they do now"
rig_key space
soon 'win maximised' False "and give the screen back"
rig_key Tab
rig_key Tab
before="$(count)"
rig_key space
soon count "$((before + 1))" "Tab goes on from the top to the page's first part"
rig_key shift+Tab
soon focused "['Close']" "Shift+Tab goes back to the top's last part"
for _ in 1 2 3 4 5; do rig_key shift+Tab; done
soon focused "['Alarms']" "and back through it to its first"
rig_key shift+Tab
before="$(count)"
rig_key space
soon count "$((before + 1))" "and from there to the page's last part"

# ------------------------------------------------- moving, filling, the menu
window before
x0=$X y0=$Y
GRAB=$((X + 100))
"$HAND" to "$GRAB" $((Y + 20)) down glide $((GRAB + 30)) $((Y + 20)) wait 200 glide $((GRAB + 230)) $((Y - 30)) up
window moved
is "$(size)" "560 by 704" "a moved window is as big as before"
is "$((X - x0 >= 200 && X - x0 <= 230 && Y - y0 == -50))" 1 "it went with the pointer ($((X - x0)), $((Y - y0)))"
x0=$X y0=$Y
"$HAND" to $((X + 100)) $((Y + 20)) double
soon 'win maximised' True "a double click fills the screen"
X=0 Y=32 W=1440 H=868
picture filled
is "$(shows '["page"]')" "[0, 41, 1440, 827]" "all of it below the menu bar"
is "$(corners filled)" square "a filled window's corners"
tidy "the top when filled"
is "$(a11y '[x["name"] for x in n if x["role"] == "button" and x["name"] in ("Maximise", "Restore")]')" "['Restore']" "its button says what it does"
"$HAND" to 100 $((Y + 20)) double
soon 'win maximised' False "and a double click gives it back"
window again
is "$X $Y $(size)" "$x0 $y0 560 by 704" "where it was"
"$HAND" to $((X + 100)) $((Y + 20)) right
sleep 0.5
rig_shot top-menu
differ() { # A B: how many pixels of two pictures aren't the same
  python3 -c '
import sys
from PIL import Image, ImageChops
a, b = (Image.open(p).convert("RGB") for p in sys.argv[1:])
r, g, b = ImageChops.difference(a, b).split()
print(ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v else 0).histogram()[255])' "$RIG_OUT/top-$1.png" "$RIG_OUT/top-$2.png"
}
[ "$(differ again menu)" -gt 5000 ] || is none "a menu" "right click on the top"
rig_key Down
rig_key Return
soon 'win minimised' True "the window menu is this window's"
shell_test Window Unminimise "$ID"
soon 'win minimised' False "back"

# ------------------------------------------------------------------ resizing
window wide
"$HAND" to $((X + W + 4)) $((Y + 300)) down wait 200 glide $((X + W + 104)) $((Y + 300)) up
x0=$X y0=$Y
window wider
is "$X $Y $(size)" "$x0 $y0 660 by 704" "by the right edge"
"$HAND" to $((X - 5)) $((Y + H + 4)) down wait 200 glide $((X - 65)) $((Y + H + 34)) up
window corner
is "$X $Y $(size)" "$((x0 - 60)) $y0 720 by 734" "by a corner"
is "$(corners corner)" round "the corners after that"

# ------------------------------------------- to a side, filled, away, hidden
rig_key super+Left
sleep 0.5
X=0 Y=32 W=720 H=868
picture side
is "$(shows '["page"]')" "[0, 41, 720, 827]" "Super+Left gives it the left half"
is "$(corners side)" square "its corners there"
is "$(px side 720 300)" "#D9DEE8" "the edge stays"
rig_key super+Up
soon 'win maximised' True "Super+Up fills"
rig_key super+Up
soon 'win maximised' False "and gives back"
rig_key super+h
soon 'win minimised' True "Super+H puts it away"
before="$(count)"
shell_test Window Unminimise "$ID"
soon 'win minimised' False "it comes back"
picture hidden
is "$(count)" "$before" "as it was"

# ------------------------------------------------------------- a small window
"$HAND" to 100 $((Y + 20)) down glide 130 $((Y + 25)) wait 200 glide 500 $((Y + 60)) up
window loose
"$HAND" to $((X + W + 4)) $((Y + 300)) down wait 200 glide $((X + 364)) $((Y + 300)) up
window narrow
is "$W" 360 "360 px wide"
tidy "the top at 360 px"
is "$(shows '["tabs"]')" "[None, None, None]" "the tabs make room"
yes "every focusable part of it has a name" python3 desktop/docker/rig/atspi_check.py --app pikko-app \
  --allow-webkit-input --require "push button:Close"
hand 'top["folded"]' click
sleep 0.5
rig_shot top-folded
a11y '"\n".join(str((" " * x["depth"], x["role"], x["name"], x["selected"], x["place"])) for x in n)' >"$RIG_OUT/top-folded-a11y.txt"
rig_key Escape
sleep 0.3
before="$(count)"
rig_key ctrl+n
soon count "$((before + 10))" "Escape closes the menu, and the keyboard is with the page"
hand 'top["folded"]' click
sleep 0.5
before="$(heard 2)"
hand '[top["folded"][0], top["folded"][1] + top["folded"][3] + 71, top["folded"][2], 32]' click
soon 'heard 2' "$((before + 1))" "one button has them in a menu"
is "$(shows '["tab"]')" 1 "and a choice there only tells the page, too"
before="$(count)"
sleep 0.3
rig_key ctrl+n
soon count "$((before + 10))" "after the mouse the keyboard is with the page again"
before="$(count)"
hand "[${PART}[0], 41 + ${PART}[1], ${PART}[2], ${PART}[3]]" click
soon count "$((before + 1))" "Add one, in the narrow window"
rig_key Tab
soon focused "['Stopwatch']" "Tab reaches the one button"
before="$(heard 1)"
rig_key space
sleep 0.5
rig_shot top-folded-keys
is "$(a11y '[(x["name"], x["focused"]) for x in n if x["role"].endswith("menu item")]')" \
  "[('Alarms', False), ('Stopwatch', True), ('World clock', False)]" "the menu's choices have names, and the shown tab's has the keyboard"
rig_key Return
soon 'heard 1' "$((before + 1))" "and the menu works with the keyboard"
soon focused "['Stopwatch']" "which then stays on the button"

"$HAND" to $((X + W + 4)) $((Y + H + 4)) down wait 200 glide $((X + 40)) $((Y + 20)) up
window least
tidy "the top at the least size"
is "$((W > 200 && W < 300 && H == 101))" 1 "the window stays big enough to use ($(size))"

# ------------------------------------------------- high contrast, large text
"$HAND" to $((X + W + 4)) $((Y + H + 4)) down wait 200 glide $((X + 564)) $((Y + 504)) up
was_told="$(told)"
gsettings set org.gnome.desktop.a11y.interface high-contrast true
soon "told_more $was_told" yes "the page is told when high contrast is switched on"
window contrast 12151C
is "$(px contrast $((X + W / 2)) $((Y + 40)))" "#12151C" "a dark line in high contrast"
was_told="$(told)"
gsettings set org.gnome.desktop.a11y.interface high-contrast false
soon "told_more $was_told" yes "and off"
# GTK takes the text size as the app starts: in the rig nothing tells it of
# a change later (the web host gives it the size from text-scaling-factor
# then). So Clock starts again for each size.
again() {
  local old="$ID"
  kill "$CLOCK_PID" 2>/dev/null || true
  rig_wait '! kill -0 "$CLOCK_PID" 2>/dev/null' 10 || is running gone "Clock ended"
  app_start clock
  CLOCK_PID="$APP_PID"
  rig_wait page_ran 30 || is "$(app_title)" "Count N" "the test page ran again"
  rig_wait '[ -n "$(win id)" ] && [ "$(win id)" != "'"$old"'" ]' 20 || is "$(win id)" new "Clock's new window"
  ID="$(win id)"
}
for text in 1.5 3.0; do
  gsettings set org.gnome.desktop.interface text-scaling-factor "$text"
  again
  window "text-$text"
  tidy "the top with text at $text"
done
[ "$(shows '["page"][1]')" -gt 41 ] || is "$(shows '["page"]')" "lower" "the top grows with its text"
gsettings set org.gnome.desktop.interface text-scaling-factor 1.0
again
is "$(shows '["page"][1]')" 41 "and is as before at the usual size"

# -------------------------------------------------------- a page that stopped
one_page() { app_json 'len(s["web_process_pids"])'; }
soon one_page 1 "one page"
was_told="$(told)"
kill -9 "$(app_json 's["web_process_pids"][0]')"
sleep 1
soon one_page 1 "its page comes back"
rig_wait page_ran 20 || true
soon "told_more $was_told" yes "a page made anew is told the contrast again"
kill -9 "$(app_json 's["web_process_pids"][0]')"
soon 'app_json "s[\"windows\"][0][\"has_view\"]"' False "a page that stops twice makes place for a card"
window stopped
is "$(corners stopped)" round "the corners around a white page"
is "$(python3 - "$RIG_OUT/top-stopped.png" "$X" "$Y" "$W" "$H" <<'PY'
import sys
from PIL import Image

px = Image.open(sys.argv[1]).convert("RGB").load()
x, y, w, h = map(int, sys.argv[2:])
rows = [r for r in range(y + 12, y + h - 12) if r != y + 40]
print({px[c, r] for r in rows for c in (x, x + 1, x + w - 2, x + w - 1)}
      | {px[c, r] for c in range(x + 12, x + w - 12) for r in (y, y + 41, y + h - 2, y + h - 1)})
PY
)" "{(255, 255, 255)}" "nothing dark is left beside the page"
"$HAND" to $((X + 100)) $((Y + 20)) double
soon 'win maximised' True "the window still works"
sleep 1
"$HAND" to 100 52 double
soon 'win maximised' False "both ways"
rig_key space
soon 'app_json "s[\"windows\"][0][\"has_view\"]"' True "Reload has the keyboard"
rig_wait page_ran 20 || is "$(app_title)" "Count N" "and the page is back"

# ------------------------------------------- another window in front, refused
window loose-again
"$HAND" to $((X + 100)) $((Y + 20)) down glide $((X + 70)) $((Y + 20)) wait 200 glide 130 100 up
app_start calculator
CALC_PID="$APP_PID"
rig_wait page_ran 30 || is "$(app_title)" "Count N" "the Calculator ran"
reply="$(app_call_as calculator '{"id":3,"body":{"call":"app_set_tab","args":{"tab":0}}}')"
is "$(json_get "$reply" 'j["err"]')" "This window has no tabs." "app_set_tab in a window without a top"
APP_BUS=org.pikkoos.Clock
rig_key super+Right
soon 'win activated' False "another window is in front"
window inactive
is "$(corners inactive)" round "the corners of a window behind"
[ "$(px inactive $((X + W / 2)) $((Y + H + 20)))" != "#000000" ] || is none "a shadow" "below a window behind"
# name_is NAME: how dark the app's name is in that picture.
name_is() {
  app_state | python3 -c '
import json, sys
from PIL import Image
px = Image.open(sys.argv[1]).convert("RGB").load()
x0, y0 = int(sys.argv[2]), int(sys.argv[3])
x, y, w, h = json.load(sys.stdin)["windows"][0]["top"]["name"]
red = min(px[x0 + c, y0 + r][0] for c in range(x, x + w) for r in range(y, y + h))
print("ink" if red < 0x40 else "quiet" if 0x60 <= red < 0x90 else red)' "$RIG_OUT/top-$1.png" "$X" "$Y"
}
is "$(name_is inactive)" quiet "the name of a window behind"
"$HAND" to $((X + 100)) $((Y + 20)) click
soon 'win activated' True "a click on the top brings it to the front"
window front
is "$(name_is front)" ink "and its name is dark again"

# --------------------------------------------- the three buttons by the mouse
hand 'top["buttons"][0]' click
soon 'win minimised' True "Minimise"
shell_test Window Unminimise "$ID"
soon 'win minimised' False "back"
window last-again
hand 'top["buttons"][1]' click
soon 'win maximised' True "Maximise"
X=0 Y=32 W=1440 H=868
hand 'top["buttons"][1]' click
soon 'win maximised' False "Restore"
window end
hand 'top["buttons"][2]' click
soon "shell_json \"[t['app_id'] for t in s['toplevels'] if t['app_id'] == 'org.pikkoos.Clock']\"" "[]" "Close"

# ------------------------------------------------------------ right to left
# Nothing else on the screen: the window is found by its edge.
kill "$CLOCK_PID" "$CALC_PID" 2>/dev/null || true
rig_wait '! kill -0 "$CLOCK_PID" 2>/dev/null && ! kill -0 "$CALC_PID" 2>/dev/null' 10 ||
  is running gone "Clock and the Calculator have ended"
export PIKKO_APP_TEST_RTL=1
app_start clock
unset PIKKO_APP_TEST_RTL
rig_wait page_ran 30 || is "$(app_title)" "Count N" "the test page ran, right to left"
window rtl
# order PARTS: how the places of those parts of the top go across.
order() {
  app_json "[p[0] for p in s['windows'][0]['top']['$1']]" | python3 -c '
import ast, sys
x = ast.literal_eval(sys.stdin.read())
print("rightwards" if x == sorted(x) else "leftwards" if x == sorted(x, reverse=True) else x)'
}
is "$(order buttons)" rightwards "right to left, Minimise, Maximise and Close stay where every window has them"
is "$(order tabs)" leftwards "and the tabs read from the right"
tidy "the top, right to left"

if [ "$BAD" != 0 ]; then
  echo "$BAD checks of the window's own top are not right" >&2
  exit 1
fi
echo "window top ok"
