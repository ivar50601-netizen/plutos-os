#!/usr/bin/env bash
# `pikko look` end to end (Task 27): the CLI, agentd with a pretend vision
# model (--fake-vision-dump/-text/-delay-ms, test builds only), the real
# helper on the trusted display, the real shell (ComputerControl1, the dot),
# and the practice sign-in page beside a window wearing KeePassXC's app id.
#   look_describes_and_hides_the_password_box
#   keepass_window_is_black_in_the_picture
#   screen_access_on_takes_effect_without_restarting_agentd
#   device_only_refuses_in_words
#   look_with_switch_off_names_the_setting
#   look_while_locked_refuses
#   looking_dot_on_during_look_off_after
#   no_screenshot_on_disk_without_the_test_flag
# The switch is the real GSettings key through the keyfile backend (R9).
# shellcheck disable=SC2016,SC2034
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh
# shellcheck source=../session-tests/shell.sh
. desktop/docker/session-tests/shell.sh

TMP="$(mktemp -d /tmp/cc-look.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in agentd probe shell labwc; do echo "--- $f log"; tail -n 30 "$TMP/$f.log" "$RIG_OUT/$f.log" 2>/dev/null >&2 || true; done; }; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
PRACTICE=org.pikkoos.CcPractice
KEEPASS=org.keepassxc.KeePassXC
FAKE_TEXT="Pretend description of a sign-in page."
CLOUD_SENTENCE="This uses a cloud model. It will see your screen (with passwords hidden)."

shell_build
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-cli
# The test-hook helper reads each app's unit from a file (the rig has no
# systemd): a window in no unit is hidden whole.
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins
cargo build --quiet --manifest-path core/Cargo.toml -p agentd --features test-hooks
PROBE="$PWD/core/target/debug/examples/probe"
PIKKO="$PWD/core/target/debug/pikko"
AGENTD_BIN="$PWD/core/target/debug/agentd"

mkdir -p "$TMP/cfg"
cat >"$TMP/cfg/rc.xml" <<XML
<?xml version="1.0"?>
<labwc_config>
  <windowRules>
    <windowRule identifier="$PRACTICE">
      <action name="MoveTo" x="100" y="60"/>
    </windowRule>
    <windowRule identifier="$KEEPASS">
      <action name="MoveTo" x="700" y="100"/>
    </windowRule>
  </windowRules>
</labwc_config>
XML

# Apps' units as the test-hook labwc and helper read them (a file per pid):
# labwc leaves an app in no unit out of the picture too.
CGROUPS="$TMP/cgroups"
mkdir -p "$CGROUPS"
export PIKKO_LABWC_TEST_CGROUP_DIR="$CGROUPS"
as_app() { # APP_ID CMD…: CMD in that app's unit, as the dock starts one (it execs)
  local id="$1"
  shift
  printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-%s@%x.service\n' "$id" "$BASHPID" >"$CGROUPS/$BASHPID"
  exec "$@"
}

export GTK_A11Y=atspi
rig_up --trusted --outputs 1 --labwc-config "$TMP/cfg"
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
PW_FIXTURE="$TMP/pw-dump.json"
echo '[]' >"$PW_FIXTURE"
export PIKKO_PW_DUMP="$PW_FIXTURE"

rig_spawn "$PROBE" toplevels >"$TMP/probe.out" 2>"$TMP/probe.log"
last_win() { jq -c --arg a "$1" 'select(.app_id == $a)' "$TMP/probe.out" 2>/dev/null | tail -n 1; }
field() { last_win "$1" | jq -r ".$2"; }

shell_start

# ---- the two windows: KeePassXC's id first, the practice page after it (it has focus)
# In a unit of its own, so it is black for being KeePassXC, not for having none.
rig_spawn as_app "$KEEPASS" \
  python3 desktop/docker/rig/ccwin.py --app-id "$KEEPASS" --title KeePassXC --colour 336699 --size 400x300 >"$TMP/keepass.out"
rig_wait 'grep -q "^ready pid=" "$TMP/keepass.out"' 20 || { cat "$TMP/keepass.out" >&2; echo "the KeePassXC-id window did not start" >&2; exit 1; }
rig_wait '[ -n "$(last_win "$KEEPASS")" ]' 20 || { echo "the compositor never listed the KeePassXC-id window" >&2; exit 1; }
rig_spawn as_app "$PRACTICE" python3 desktop/docker/rig/practice/practice_app.py --page login >"$TMP/login.out" 2>&1
PAGE_PID="$RIG_LAST_PID"
rig_wait 'grep -q "^ready" "$TMP/login.out"' 30 || { cat "$TMP/login.out" >&2; echo "login page did not start" >&2; exit 1; }
rig_wait '[ -n "$(last_win "$PRACTICE")" ] && [ "$(( $(field "$PRACTICE" state) & 1 ))" -eq 1 ]' 20 \
  || { echo "the practice page never showed up focused" >&2; exit 1; }
sleep 1
python3 desktop/docker/rig/atspi_record.py login "$TMP/login.json" --pid "$PAGE_PID" --extents
ext() { jq -r ".extents.$1.$2" "$TMP/login.json"; }

# Something in both boxes (a throwaway fixture), so a black box means something.
rig_type alice
rig_key Tab
rig_type aaaaaa
sleep 1

start_agentd() { # start_agentd ARG…: a fresh agentd on the default socket
  [ -z "${AGENTD_PID:-}" ] || { kill "$AGENTD_PID" 2>/dev/null || true; wait "$AGENTD_PID" 2>/dev/null || true; }
  rm -f "$XDG_RUNTIME_DIR/pikko/agentd.sock"
  rig_spawn "$AGENTD_BIN" --fake-system --fake-cloud "$@" >>"$TMP/agentd.log" 2>&1
  AGENTD_PID="$RIG_LAST_PID"
  rig_wait '[ -S "$XDG_RUNTIME_DIR/pikko/agentd.sock" ]' 15 || { echo "agentd did not start" >&2; exit 1; }
}
AGENTD_PID=""
DUMP="$TMP/dump"
start_agentd --fake-vision-dump "$DUMP" --fake-vision-text "$FAKE_TEXT"
rig_wait '[ "$(shell_json "s[\"indicator\"]")" != "Assistant off" ]' 20 || true

"$PIKKO" models set cloud_vision_model fake/vision >/dev/null

# look_out: runs `pikko look` once; OUT and RC.
look_out() {
  OUT="$("$PIKKO" look 2>&1)" && RC=0 || RC=$?
}
approve_id() { printf '%s\n' "$1" | sed -n 's/^Run: pikko approve \(.*\)$/\1/p' | head -n 1; }

# ---- look_with_switch_off_names_the_setting (the default is off)
look_out
rig_assert_eq "$RC" 2 "a look with screen access off is refused"
case "$OUT" in
  *"screen access is off"*"pikko screen-access on"*) ;;
  *) rig_assert_eq "$OUT" "words naming the setting" "the refusal names screen access and the command" ;;
esac
echo "ok: look_with_switch_off_names_the_setting"

# ---- screen_access_on_takes_effect_without_restarting_agentd
PID_BEFORE="$AGENTD_PID"
"$PIKKO" screen-access on
look_out
rig_assert_eq "$RC" 3 "after on, a look asks for an OK"
ID="$(approve_id "$OUT")"
[ -n "$ID" ] || { echo "no approval id in: $OUT" >&2; exit 1; }
"$PIKKO" decline "$ID" >/dev/null
"$PIKKO" screen-access off
look_out
rig_assert_eq "$RC" 2 "after off, a look is refused again"
"$PIKKO" screen-access on
rig_assert_eq "$AGENTD_PID" "$PID_BEFORE" "the same agentd process throughout"
kill -0 "$AGENTD_PID"
look_out
rig_assert_eq "$RC" 3 "and on allows it again"
"$PIKKO" decline "$(approve_id "$OUT")" >/dev/null
echo "ok: screen_access_on_takes_effect_without_restarting_agentd"

# ---- device_only_refuses_in_words
"$PIKKO" device-only on >/dev/null
look_out
rig_assert_eq "$RC" 2 "This device only refuses a cloud look"
# With the text loop on (the default) the look goes to the on-device model
# (Task 38); none is set here, so it is refused with the words that say how
# to choose one, as a real agentd says them (the fake source plays the
# on-device model only with --fake-local-script, Task 39).
case "$OUT" in
  *"keep everything on the device"*) ;;
  *"which on-device model"*"pikko models set local_agent_model"*) ;;
  *) rig_assert_eq "$OUT" "the device-only words" "refused in words" ;;
esac
"$PIKKO" device-only off >/dev/null
echo "ok: device_only_refuses_in_words"

# ---- look_while_locked_refuses
touch "$XDG_RUNTIME_DIR/pikko/fake-locked"
look_out
rig_assert_eq "$RC" 2 "a locked screen refuses"
rig_assert_eq "$OUT" "I can do that after you unlock." "in plain words"
rm -f "$XDG_RUNTIME_DIR/pikko/fake-locked"
echo "ok: look_while_locked_refuses"

# ---- look_describes_and_hides_the_password_box
rig_assert_eq "$(shell_json 's["looking"]')" False "no dot before the look"
rig_shot ref
look_out
rig_assert_eq "$RC" 3 "a look asks first"
echo "$OUT"
rig_assert_eq "$(printf '%s\n' "$OUT" | sed -n 1p)" "Look at your screen" "the summary"
rig_assert_eq "$(printf '%s\n' "$OUT" | sed -n 2p)" "  $CLOUD_SENTENCE" "the cloud sentence is the first detail"
ID="$(approve_id "$OUT")"
[ -n "$ID" ] || { echo "no 'Run: pikko approve <id>' in: $OUT" >&2; exit 1; }
rig_assert_eq "$(printf '%s\n' "$OUT" | tail -n 1)" "Run: pikko approve $ID" "the last line says how to go ahead"
[ ! -e "$DUMP/last.png" ] || { echo "a picture exists before anyone approved the look" >&2; exit 1; }
APPROVED="$("$PIKKO" approve "$ID")"
echo "$APPROVED"
rig_assert_eq "$(printf '%s\n' "$APPROVED" | sed -n 1p)" "$FAKE_TEXT" "the fake text is printed"
[ -f "$DUMP/last.png" ] || { echo "the fake model was given no picture" >&2; exit 1; }
rig_assert_eq "$(shell_json 's["looking"]')" False "the dot is off after the look"

KP="$(field "$KEEPASS" x) $(field "$KEEPASS" y) $(field "$KEEPASS" width) $(field "$KEEPASS" height)"
PX=$(( $(field "$PRACTICE" x) + $(ext Password x) ))
PY=$(( $(field "$PRACTICE" y) + $(ext Password y) ))
UX=$(( $(field "$PRACTICE" x) + $(ext Username x) ))
UY=$(( $(field "$PRACTICE" y) + $(ext Username y) ))
echo "password box: $PX $PY $(ext Password width) $(ext Password height); username: $UX $UY; keepass: $KP"
python3 - "$DUMP/last.png" "$RIG_OUT/ref.png" \
  "$PX" "$PY" "$(ext Password width)" "$(ext Password height)" \
  "$UX" "$UY" "$(ext Username width)" "$(ext Username height)" $KP <<'PY'
import sys

from PIL import Image

last = Image.open(sys.argv[1]).convert("RGB")
ref = Image.open(sys.argv[2]).convert("RGB")
nums = [int(float(v)) for v in sys.argv[3:]]
pw, user, kp = nums[0:4], nums[4:8], nums[8:12]
if last.size != ref.size:
    sys.exit(f"the picture is {last.size}, the screen is {ref.size}: the rectangles are in layout points, so the scale must be 1")


def crop(img, r):
    x, y, w, h = r
    return img.crop((x, y, x + w, y + h))


def all_black(img):
    return img.getextrema() == ((0, 0), (0, 0), (0, 0))


def has_non_black(img):
    return not all_black(img)


# The fixture is not vacuous: the real screen shows something in those rectangles.
assert has_non_black(crop(ref, pw)), "the screen shows nothing in the password box"
assert has_non_black(crop(ref, user)), "the screen shows nothing in the Username box"
assert has_non_black(crop(ref, kp)), "the KeePassXC-id window is not on the screen"

assert all_black(crop(last, pw)), "the password box is not pure black in the picture"
assert crop(last, user).tobytes() == crop(ref, user).tobytes(), "the Username box changed in the picture"
print("the password box is pure black; the Username box is unchanged")
if all_black(crop(last, kp)):
    print("the KeePassXC-id window is pure black")
else:
    sys.exit("the KeePassXC-id window is not entirely black in the picture")
PY
echo "ok: look_describes_and_hides_the_password_box"
echo "ok: keepass_window_is_black_in_the_picture"

# ---- looking_dot_on_during_look_off_after (a slow model makes the window wide enough to poll)
start_agentd --fake-vision-dump "$DUMP" --fake-vision-text "$FAKE_TEXT" --fake-vision-delay-ms 1500
look_out
rig_assert_eq "$RC" 3 "a look asks first (slow model)"
ID="$(approve_id "$OUT")"
rig_assert_eq "$(shell_json 's["looking"]')" False "the dot is off before the approval"
"$PIKKO" approve "$ID" >"$TMP/slow.out" 2>&1 &
SLOW=$!
rig_wait '[ "$(shell_json "s[\"looking\"]")" = True ]' 10 || { wait "$SLOW" || true; echo "the dot never came on during the look" >&2; exit 1; }
wait "$SLOW"
rig_assert_eq "$(head -n 1 "$TMP/slow.out")" "$FAKE_TEXT" "the slow look still answers"
rig_assert_eq "$(shell_json 's["looking"]')" False "the dot is off after the look"
echo "ok: looking_dot_on_during_look_off_after"

# ---- no_screenshot_on_disk_without_the_test_flag
snapshot() {
  find "$XDG_RUNTIME_DIR" "$HOME" /tmp -xdev -type f -not -path "$RIG_OUT/*" -not -path "$TMP/*" \
    -not -name '*.log' -not -path '/tmp/rig-out/*' 2>/dev/null | LC_ALL=C sort
}
rm -rf "$DUMP"
start_agentd --fake-vision-text "$FAKE_TEXT"
snapshot >"$TMP/files-before.txt"
touch "$TMP/marker"
look_out
rig_assert_eq "$RC" 3 "a look asks first (no dump flag)"
ID="$(approve_id "$OUT")"
rig_assert_eq "$("$PIKKO" approve "$ID" | head -n 1)" "$FAKE_TEXT" "the look works without the dump flag"
snapshot >"$TMP/files-after.txt"
diff "$TMP/files-before.txt" "$TMP/files-after.txt" || { echo "a look left new files on disk" >&2; exit 1; }
[ ! -e "$DUMP" ] || { echo "the dump folder appeared without the flag" >&2; exit 1; }
NEWPNG="$(find "$XDG_RUNTIME_DIR" "$HOME" /tmp -xdev -newer "$TMP/marker" \( -iname '*.png' -o -iname '*.jpg' \) -not -path "$RIG_OUT/*" -not -path "$TMP/*" 2>/dev/null | head -n 3)"
[ -z "$NEWPNG" ] || { echo "a picture was written: $NEWPNG" >&2; exit 1; }
echo "ok: no_screenshot_on_disk_without_the_test_flag"

echo "cc_look OK"
