#!/usr/bin/env bash
# The helper's pictures of a turned screen (KB #75). A copy of a turned
# screen comes in the screen's own pixel order: the helper turns it upright
# before anything goes by it, so a point given in the picture is that spot
# on the screen, and Task 24's black-out lines up with the windows.
#
# One screen, HEADLESS-1, turned and scaled, with three apps in their own
# app units: Hidden (red, not allowed), Target (green, not allowed; it logs
# its clicks) and, focused, Shown (blue, allowed: see and see text). The
# helper runs under the test driver, copied as `agentd`, as only agentd's
# pikko-input-helper is offered the compositor's capture mask.
#   the_picture_is_upright           (its size, and each window's colour at its points)
#   a_click_by_point_lands_on_the_window_in_the_picture
#   the_black_out_lines_up           (refused windows black, the allowed one whole)
# each on a screen turned 90 at scale 2 and on one flipped and turned 270
# at scale 1.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
cd "$(dirname "$0")/../../.."
# shellcheck source=../rig/rig.sh
. desktop/docker/rig/rig.sh

TMP="$(mktemp -d /tmp/cc-pap-rotated.XXXXXX)"
# shellcheck disable=SC2154
trap 'rc=$?; [ "$rc" -eq 0 ] || { for f in "$TMP"/*.out "$TMP"/*.err "$TMP"/*.log "${RIG_OUT:-/nonexistent}/labwc.log"; do [ -f "$f" ] || continue; echo "--- $f" >&2; tail -n 20 "$f" | cut -c -600 >&2; done; }; rig_down; rm -rf "$TMP"' EXIT

: "${RIG_LABWC:?run through desktop/docker/cc-tests/run.sh}"
HIDDEN=org.pikkoos.Hidden
TARGET=org.pikkoos.Target
SHOWN=org.pikkoos.Shown

cargo build --quiet --manifest-path core/Cargo.toml -p pikko-wl-protocols --example probe
cargo build --quiet --manifest-path core/Cargo.toml -p pikko-input-helper --features test-hooks --bins --examples
PROBE="$PWD/core/target/debug/examples/probe"

BIN="$TMP/bin"
mkdir -p "$BIN"
cp "$PWD/core/target/debug/examples/drive" "$BIN/agentd"
DRIVE="$BIN/agentd"
export PIKKO_INPUT_HELPER="$PWD/core/target/debug/pikko-input-helper"
echo '{}' >"$TMP/guard.json"

CGROUPS="$TMP/cgroups"
mkdir -p "$CGROUPS"
export PIKKO_LABWC_TEST_CGROUP_DIR="$CGROUPS"

fail() { echo "$*" >&2; exit 1; }

as_app() { # UNIT CMD…: CMD as an app in that unit (it execs)
  local unit="$1"
  shift
  printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/%s\n' "$unit" >"$CGROUPS/$BASHPID"
  exec "$@"
}

last_win() { jq -c --arg a "$1" 'select(.app_id == $a)' "$TMP/toplevels.out" 2>/dev/null | tail -n 1; }
field() { last_win "$1" | jq -r ".$2"; }

failures=()
check() { # WHAT GOT WANT
  if [ "$2" = "$3" ]; then
    echo "ok: $1"
  else
    echo "FAILED: $1: got '$2', want '$3'" >&2
    failures+=("$1")
  fi
}

# stdin: drive's answers. One JSON line per picture: its size, origin and
# scale, the number of red, green and blue pixels, the colour at each
# layout point X Y given (through the picture's origin and scale, as the
# model's points are), and the middle of the green pixels in layout points.
PICS='
import base64, io, json, sys
from PIL import Image
pts = [(float(sys.argv[i]), float(sys.argv[i + 1])) for i in range(1, len(sys.argv), 2)]
for line in sys.stdin:
    try:
        ans = json.loads(line)
    except ValueError:
        continue
    if ans.get("kind") != "capture":
        if ans.get("kind") == "error":
            print(json.dumps({"error": json.dumps(ans)[:300]}))
        continue
    v = ans["value"]
    ox, oy, s = v["origin"]["x"], v["origin"]["y"], v["scale"]
    im = Image.open(io.BytesIO(base64.b64decode(v["png"]))).convert("RGB")
    w, h = im.size
    data = im.tobytes()
    count = {"red": 0, "green": 0, "blue": 0}
    gx = gy = 0
    for i in range(0, len(data), 3):
        px = data[i:i + 3]
        if px == b"\xff\x00\x00":
            count["red"] += 1
        elif px == b"\x00\xff\x00":
            count["green"] += 1
            gx += (i // 3) % w
            gy += (i // 3) // w
        elif px == b"\x00\x00\xff":
            count["blue"] += 1
    at = []
    for x, y in pts:
        px, py = int((x - ox) * s), int((y - oy) * s)
        if 0 <= px < w and 0 <= py < h:
            at.append("#%02X%02X%02X" % im.getpixel((px, py)))
        else:
            at.append("outside")
    green = None
    if count["green"]:
        n = count["green"]
        green = [round(ox + (gx / n + 0.5) / s), round(oy + (gy / n + 0.5) / s)]
    print(json.dumps({"w": w, "h": h, "scale": "%g" % s, **count, "at": at, "green_mid": green}))
'
RIGHTS='{"op":"pap_rights","rights":{"'"$SHOWN"'":3}}'
CAPTURE='{"op":"capture","window":null}'

# one_case TRANSFORM SCALE MODE: the screen 700x1000 points upright (MODE
# is its pixels in its own order), the three apps on it, and every check.
one_case() {
  local transform="$1" scale="$2" mode="$3" case="$1 at scale $2"
  mkdir -p "$TMP/cfg"
  cat >"$TMP/cfg/rc.xml" <<XML
<?xml version="1.0"?>
<labwc_config>
  <windowRules>
    <windowRule identifier="$HIDDEN"><action name="MoveTo" x="50" y="80"/></windowRule>
    <windowRule identifier="$TARGET"><action name="MoveTo" x="450" y="160"/></windowRule>
    <windowRule identifier="$SHOWN"><action name="MoveTo" x="100" y="400"/></windowRule>
  </windowRules>
</labwc_config>
XML
  rig_up --trusted --labwc-config "$TMP/cfg" --outputs 1
  export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
  mkdir -p "$HOME"
  wlr-randr --output HEADLESS-1 --custom-mode "$mode" --transform "$transform" --scale "$scale" --pos 0,0
  local turned
  turned="$(printf '.[] | select(.name == "HEADLESS-1") | (.transform == "%s" and .scale == %s)' "$transform" "$scale")"
  rig_wait "wlr-randr --json | jq -e '$turned' >/dev/null" 10 \
    || fail "HEADLESS-1 would not turn $transform at scale $scale: $(wlr-randr --json)"

  : >"$TMP/toplevels.out"
  rig_spawn "$PROBE" toplevels >"$TMP/toplevels.out" 2>"$TMP/toplevels.err"
  (as_app "app-pikko-$HIDDEN@1.service" "$PROBE" pap-popup "$HIDDEN" FF0000 300x200) \
    </dev/null >"$TMP/hidden.out" 2>"$TMP/hidden.err" &
  RIG_PIDS+=("$!")
  rig_wait "grep -q '\"mapped\":true' '$TMP/hidden.out'" 15 || fail "Hidden did not map"
  : >"$TMP/target.log"
  (as_app "app-pikko-$TARGET@3.service" python3 desktop/docker/rig/ccwin.py --app-id "$TARGET" \
    --title Target --colour 00FF00 --size 180x140 --log "$TMP/target.log") \
    </dev/null >"$TMP/target.out" 2>"$TMP/target.err" &
  RIG_PIDS+=("$!")
  rig_wait "grep -q '^ready pid=' '$TMP/target.out'" 20 || fail "Target did not start"
  (as_app "app-pikko-$SHOWN@2.service" "$PROBE" pap-popup "$SHOWN" 0000FF 500x400) \
    </dev/null >"$TMP/shown.out" 2>"$TMP/shown.err" &
  RIG_PIDS+=("$!")
  rig_wait "grep -q '\"mapped\":true' '$TMP/shown.out'" 15 || fail "Shown did not map"
  rig_wait '[ -n "$(last_win "$SHOWN")" ] && [ -n "$(last_win "$TARGET")" ] && [ "$(( $(field "$SHOWN" state) & 1 ))" -eq 1 ]' 15 \
    || fail "Shown never showed up focused: $(cat "$TMP/toplevels.out")"
  sleep 1

  local hx hy sx sy sw sh tx ty tw th
  read -r hx hy < <(echo "$(field "$HIDDEN" x) $(field "$HIDDEN" y)")
  read -r sx sy sw sh < <(echo "$(field "$SHOWN" x) $(field "$SHOWN" y) $(field "$SHOWN" width) $(field "$SHOWN" height)")
  read -r tx ty tw th < <(echo "$(field "$TARGET" x) $(field "$TARGET" y) $(field "$TARGET" width) $(field "$TARGET" height)")
  echo "$case: Hidden at $hx,$hy; Target at $tx,$ty ${tw}x$th; Shown at $sx,$sy ${sw}x$sh"
  local HID TGT CRN DESK
  HID="$((hx + 150)) $((hy + 100))"
  TGT="$((tx + tw / 2)) $((ty + th / 2))"
  CRN="$((sx + sw - 20)) $((sy + sh - 20))"
  DESK="650 950"

  # shellcheck disable=SC2086
  "$DRIVE" "$CAPTURE" "$RIGHTS" "$CAPTURE" 2>"$TMP/pics.err" \
    | python3 -c "$PICS" $HID $TGT $CRN $DESK >"$TMP/pics.out"
  cat "$TMP/pics.out"
  [ "$(wc -l <"$TMP/pics.out")" -eq 2 ] || fail "$case: two pictures wanted: $(cat "$TMP/pics.out")"
  local plain masked
  plain="$(sed -n 1p "$TMP/pics.out")"
  masked="$(sed -n 2p "$TMP/pics.out")"

  # ---- the_picture_is_upright
  local want_w want_h
  want_w="$(python3 -c "print(round(700 * $scale))")"
  want_h="$(python3 -c "print(round(1000 * $scale))")"
  check "the_picture_is_upright ($case: its size and scale)" \
    "$(jq -r '"\(.w)x\(.h) \(.scale)"' <<<"$plain")" "${want_w}x$want_h $scale"
  check "the_picture_is_upright ($case: each window's colour at its points)" \
    "$(jq -r '.at[0:3] | join(" ")' <<<"$plain")" "#FF0000 #00FF00 #0000FF"

  # ---- a_click_by_point_lands_on_the_window_in_the_picture: the middle
  # of Target's pixels in the picture, as a point, clicked.
  local gx gy
  read -r gx gy < <(jq -r '.green_mid // [-1, -1] | "\(.[0]) \(.[1])"' <<<"$plain")
  echo "$case: Target's pixels are around $gx,$gy in the picture"
  check "a_click_by_point_lands_on_the_window_in_the_picture ($case: the point is on Target)" \
    "$([ "$gx" -ge "$tx" ] && [ "$gx" -lt $((tx + tw)) ] && [ "$gy" -ge "$ty" ] && [ "$gy" -lt $((ty + th)) ] && echo on || echo off)" on
  : >"$TMP/target.log"
  "$DRIVE" --fake-guard "$TMP/guard.json" \
    "{\"op\":\"perform\",\"action\":{\"kind\":\"click\",\"target\":{\"point\":{\"x\":$gx,\"y\":$gy}},\"button\":\"left\",\"count\":1}}" \
    >"$TMP/click.out" 2>"$TMP/click.err" || true
  echo "$case: click: $(cut -c -300 "$TMP/click.out")"
  rig_wait "grep -qx 'press:1' '$TMP/target.log'" 5 || true
  check "a_click_by_point_lands_on_the_window_in_the_picture ($case: Target got it)" \
    "$(grep -cx 'press:1' "$TMP/target.log" || true)" 1

  # ---- the_black_out_lines_up
  check "the_black_out_lines_up ($case: no pixel of a refused app)" \
    "$(jq -r '"\(.red) \(.green)"' <<<"$masked")" "0 0"
  check "the_black_out_lines_up ($case: black at the refused windows and the desktop)" \
    "$(jq -r '"\(.at[0]) \(.at[1]) \(.at[3])"' <<<"$masked")" "#000000 #000000 #000000"
  check "the_black_out_lines_up ($case: the allowed window whole)" \
    "$(jq -r '"\(.at[2]) \(.blue)"' <<<"$masked")" "#0000FF $(jq -r .blue <<<"$plain")"
  rig_down
}

one_case 90 2 2000x1400
one_case flipped-270 1 1000x700

[ "${#failures[@]}" -eq 0 ] || fail "failed: ${failures[*]}"
echo "pap_rotated OK"
