#!/usr/bin/env bash
# Session test: the Try-mode note (os/live/pikko-live-note). It is built and started
# under the rig's labwc, as the live session's user unit does, and:
# - AT-SPI reads its words, exactly (the plan's R8 text), on every screen: one note
#   per output, and none is a focusable node
# - it takes no keyboard focus: keys typed after it appears still reach the window
#   that had them
# - it takes no clicks: a click on the note reaches the window underneath
#   desktop/docker/rig-run.sh desktop/docker/session-tests/run.sh live_note
# rig_wait takes its command in single quotes on purpose; it is eval'd later.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -uo pipefail
cd "$(dirname "$0")/../../.." || exit 2
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
trap rig_down EXIT

WORDS="Trying Plutos OS. Nothing on this computer is touched."

# Its own workspace and lockfile; the target folder is the rig's (writable) one.
CARGO_TARGET_DIR="$PWD/desktop/target/live-note" \
  cargo build -q --manifest-path os/live/pikko-live-note/Cargo.toml --locked || exit 1
NOTE="$PWD/desktop/target/live-note/debug/pikko-live-note"
cargo build -q --manifest-path desktop/Cargo.toml --locked -p rig-probe --bin rig-click || exit 1
CLICK="$PWD/desktop/target/debug/rig-click"

rig_up --outputs 2 || exit 1
rig_output_place
OUTPUTS="$(rig_output_names | sort -V | tr '\n' ' ')"
rig_assert_eq "$OUTPUTS" "HEADLESS-1 HEADLESS-2 " "the rig has two screens"

# Two windows before the note comes. A maximised one that logs clicks (clicked on once,
# with no note yet, to show a click at the note's place reaches it), then a text editor
# on top of it, which has the keyboard.
TYPED="$RIG_OUT/live-note-typed.txt"
CLICKS="$RIG_OUT/live-note-clicks.txt"
rm -f "$TYPED" "$CLICKS"
rig_spawn python3 "$PWD/desktop/docker/rig/clicklog.py" "$CLICKS" >"$RIG_OUT/live-note-clicklog.log" 2>&1
pixel_of() { rig_shot_output "px-$1" "$1" && rig_pixel "px-$1" "$2" "$3"; }
rig_wait '[ "$(pixel_of HEADLESS-1 720 8)" != "#000000" ]' 30 ||
  rig_assert_eq "$(pixel_of HEADLESS-1 720 8)" "the click window's colour" "the click window is drawn"
"$CLICK" 720 15 2880 900
rig_wait '[ -s "$CLICKS" ]' 10 || { cat "$RIG_OUT/live-note-clicklog.log" >&2; rig_assert_eq "no click" "a click" "the click window gets a click with no note"; }
: >"$CLICKS"
rig_spawn python3 "$PWD/desktop/docker/rig/testapp.py" --record "$TYPED" Typing >"$RIG_OUT/live-note-typing.log" 2>&1
# The editor's text area is #13579B (testapp.py): it is up, and has the keyboard.
has_editor() {
  rig_shot_output editor HEADLESS-1 && python3 - "$RIG_OUT/editor.png" <<'PY'
import sys

from PIL import Image

colours = Image.open(sys.argv[1]).convert("RGB").getcolors(1 << 24) or []
sys.exit(0 if any(c == (0x13, 0x57, 0x9B) for _n, c in colours) else 1)
PY
}
rig_wait has_editor 30 || rig_assert_eq "no #13579B on screen" "the editor" "the editor is drawn"
wtype -- x
rig_wait '[ "$(cat "$TYPED" 2>/dev/null)" = x ]' 15 ||
  rig_assert_eq "$(cat "$TYPED" 2>/dev/null)" "x" "the editor takes keys before the note starts"

# What the top centre of each screen looks like before the note.
BEFORE_1="$(pixel_of HEADLESS-1 720 8)"
BEFORE_2="$(pixel_of HEADLESS-2 720 8)"

# --- the note
rig_spawn "$NOTE" >"$RIG_OUT/live-note.log" 2>&1
NOTE_PID="$RIG_LAST_PID"
rig_wait 'python3 desktop/docker/rig/atspi_check.py --app pikko-live-note --require "label:$WORDS"' 30 || {
  cat "$RIG_OUT/live-note.log" >&2
  python3 desktop/docker/rig/atspi_check.py --app pikko-live-note --require "label:$WORDS" >&2
  rig_assert_eq "no such label" "$WORDS" "AT-SPI reads the note's words"
}
python3 desktop/docker/rig/atspi_check.py --app pikko-live-note --require "label:$WORDS" ||
  rig_assert_eq "problems" "none" "the note has no focusable node and says its words"

# One note per screen: a label with the words for each (frames of the same app).
count_notes() {
  python3 - "$WORDS" <<'PY'
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi

want = sys.argv[1]
n = 0


def walk(a, depth=0):
    global n
    if a.get_role_name() == "label" and (a.get_name() or "") == want:
        n += 1
    if depth < 8:
        for i in range(a.get_child_count()):
            c = a.get_child_at_index(i)
            if c is not None:
                walk(c, depth + 1)


d = Atspi.get_desktop(0)
for i in range(d.get_child_count()):
    app = d.get_child_at_index(i)
    if app is not None and app.get_name() == "pikko-live-note":
        walk(app)
print(n)
PY
}
rig_wait '[ "$(count_notes)" = 2 ]' 15 || rig_assert_eq "$(count_notes)" 2 "one note per screen (AT-SPI)"
# And it is drawn on each: the dark bar is under the top centre of both screens.
# dark HEX: every channel below 0x40 (the note's bar is #252930 or #12161D).
dark() {
  local h="${1#\#}"
  [ "$((16#${h:0:2}))" -lt 64 ] && [ "$((16#${h:2:2}))" -lt 64 ] && [ "$((16#${h:4:2}))" -lt 64 ]
}
for o in HEADLESS-1 HEADLESS-2; do
  case "$o" in HEADLESS-1) before="$BEFORE_1" ;; *) before="$BEFORE_2" ;; esac
  bar() { local p; p="$(pixel_of "$o" 720 8)" && [ "$p" != "$before" ] && dark "$p"; }
  rig_wait bar 10 || rig_assert_eq "$(pixel_of "$o" 720 8) (was $before)" "a dark bar" "$o shows the note"
done

# It takes no keyboard: the editor still gets every key.
wtype -- "yz"
rig_wait '[ "$(cat "$TYPED")" = "xyz" ]' 10 ||
  rig_assert_eq "$(cat "$TYPED")" "xyz" "keys still reach the window that had them"

# It takes no clicks: a click on the note reaches the window underneath.
"$CLICK" 720 15 2880 900
rig_wait '[ -s "$CLICKS" ]' 10 || rig_assert_eq "no click" "a click" "a click on the note reaches the window below"
rig_assert_eq "$(cat "$CLICKS")" "720 15" "the click arrives where it was made"
kill -0 "$NOTE_PID" 2>/dev/null || rig_assert_eq "exited" "running" "the note is still running"
echo "live note ok"
