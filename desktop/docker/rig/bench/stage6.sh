#!/usr/bin/env bash
# The PAP benchmark's stage 6 measurement (plan Task 37): what the helper's
# damage-tile capture of a canvas (Task 35) costs, at the `canvas_fps` cap
# (5 a second by default). run_bench.sh runs it for --stage 6 and up; on its
# own, inside the rig:
#
#   desktop/docker/rig-run.sh desktop/docker/rig/bench/stage6.sh --out DIR [--secs 20]
#
# --secs is how long each case asks (2 to 55; 20 by default); --quick is 5.
#
# The screen is 1920x1080, and on it one plain window of 1920x1080 (no tree:
# with the pixels right it is one canvas, Task 34) drawn by
# `probe pap-anim`. Four cases, each with a fresh helper started the way
# agentd starts it (the test driver, copied as agentd):
#   still     nothing on the canvas changes; the canvas is asked for back
#             to back
#   anim-50   the top half of the canvas changes every frame (about 30 a
#             second, a new colour each time); asked for back to back, so
#             the cap sets the pace
#   anim-100  all of it changes every frame; asked for back to back
#   idle-100  all of it changes every frame, but after the first picture
#             nobody asks: what the helper costs while a canvas it has
#             pictured goes on moving
# For each, the helper is sampled at 10 Hz (sample_helper.py) while the
# asks run, into DIR/helper/canvas-<case>.jsonl, and one line goes to
# DIR/stage6.jsonl: the asks, the pictures, each ask's time, the helper's
# copies and how many tiles each changed (from its test-hook lines).
# report.py turns them into the "Damage-tile capture" row.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
cd "$REPO"

out="" secs=20
while [ "$#" -gt 0 ]; do
  case "$1" in
    --out) out="${2:-}"; shift 2 ;;
    --secs) secs="${2:-}"; shift 2 ;;
    --quick) secs=5; shift ;;
    *) echo "stage6: unknown option $1 (--out DIR [--secs S] [--quick])" >&2; exit 2 ;;
  esac
done
[ -n "$out" ] || { echo "stage6: --out DIR is needed" >&2; exit 2; }
# (idle-100 holds its helper with the driver's wait:, which waits 60 s at most)
[[ "$secs" =~ ^[0-9]+$ ]] && [ "$secs" -ge 2 ] && [ "$secs" -le 55 ] || { echo "stage6: --secs takes 2 to 55" >&2; exit 2; }
mkdir -p "$out/helper"
OUT="$(cd "$out" && pwd)"
LINES="$OUT/stage6.jsonl"

: "${RIG_LABWC:=/src/os/pikko-labwc/out/test/usr/bin/labwc}"
export RIG_LABWC RIG_TRUSTED=1
[ -x "$RIG_LABWC" ] || { echo "stage6: no test-hook labwc at $RIG_LABWC (os/pikko-labwc/build-run.sh --test-hooks)" >&2; exit 1; }
# shellcheck source=../rig.sh
. "$REPO/desktop/docker/rig/rig.sh"
# shellcheck source=../../cc-tests/pap_lib.sh
. "$REPO/desktop/docker/cc-tests/pap_lib.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/pap-stage6.XXXXXX")"
ANIM_PID="" DRIVE_PID="" SAMPLER_PID=""
stop_pid() { [ -z "$1" ] || { kill "$1" 2>/dev/null || true; wait "$1" 2>/dev/null || true; }; }
trap 'stop_pid "$SAMPLER_PID"; stop_pid "$DRIVE_PID"; stop_pid "$ANIM_PID"; rig_down 2>/dev/null || true; rm -rf "$TMP"' EXIT

pap_build "$TMP/pap"
PROBE="$REPO/core/target/debug/examples/probe"
APP=org.pikkoos.Anim
W=1920 H=1080

mkdir -p "$TMP/cfg"
cat >"$TMP/cfg/rc.xml" <<XML
<?xml version="1.0"?>
<labwc_config>
  <windowRules>
    <windowRule identifier="$APP" serverDecoration="no"><action name="MoveTo" x="0" y="0"/></windowRule>
  </windowRules>
</labwc_config>
XML
rig_up --trusted --labwc-config "$TMP/cfg" --outputs 1
wlr-randr --output HEADLESS-1 --custom-mode "${W}x${H}" --pos 0,0 >/dev/null
export XDG_SESSION_TYPE=wayland HOME="$TMP/home"
mkdir -p "$HOME"
echo '{}' >"$TMP/guard.json"
RIGHTS='{"op":"pap_rights","rights":{"'"$APP"'":11}}' # see, see text and pixels
OUTPUT_MODE="$(wlr-randr 2>/dev/null | awk '/current/ {print $1; exit}')"

unit=0
one_case() { # CASE PERCENT ASKED
  local case="$1" pct="$2" asked="$3" rc=0
  unit=$((unit + 1))
  : >"$TMP/anim.out"
  (
    printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-pikko-%s@%s.service\n' "$APP" "$unit" \
      >"$PIKKO_LABWC_TEST_CGROUP_DIR/$BASHPID"
    exec "$PROBE" pap-anim "$APP" "${W}x${H}" "$pct"
  ) </dev/null >"$TMP/anim.out" 2>"$TMP/anim.err" &
  ANIM_PID=$!
  rig_wait "grep -q '\"mapped\":true' '$TMP/anim.out'" 15 || { echo "stage6: $case: the window did not map" >&2; return 1; }
  sleep 1
  rm -f "$TMP/stop"
  local asks=(pap-canvas-loop:"$secs")
  [ "$asked" = 1 ] || asks=("wait:$TMP/stop")
  "$DRIVE" --fake-guard "$TMP/guard.json" "$RIGHTS" "pap-canvas:$APP" "${asks[@]}" \
    >"$TMP/drive.out" 2>"$TMP/drive.err" &
  DRIVE_PID=$!
  # Sampled once the first picture is in: the asks alone.
  rig_wait "grep -q '\"kind\":\"capture\"\\|\"kind\":\"error\"' '$TMP/drive.out'" 60 \
    || { echo "stage6: $case: no first picture: $(tail -n 3 "$TMP/drive.err")" >&2; return 1; }
  local copies_before
  copies_before="$(grep -c 'canvas: copied' "$TMP/drive.err" || true)"
  python3 "$HERE/sample_helper.py" --name pikko-input-helper --parent "$DRIVE_PID" \
    --out "$OUT/helper/canvas-$case.jsonl" --seconds "$((secs - 1))" --wait 5 &
  SAMPLER_PID=$!
  if [ "$asked" = 1 ]; then
    wait "$DRIVE_PID" || rc=$?
  else
    sleep "$secs"
    touch "$TMP/stop"
    wait "$DRIVE_PID" || rc=$?
  fi
  DRIVE_PID=""
  wait "$SAMPLER_PID" 2>/dev/null || true
  SAMPLER_PID=""
  stop_pid "$ANIM_PID"
  ANIM_PID=""
  python3 - "$TMP/drive.out" "$TMP/drive.err" "$case" "$pct" "$asked" "$rc" "$copies_before" \
    "${W}x${H}" "$OUTPUT_MODE" "$secs" >>"$LINES" <<'PY'
import json, re, sys
outf, errf, case, pct, asked, rc, before, window, mode, secs = sys.argv[1:]
line = {"bench": "canvas", "case": case, "percent": int(pct), "asked": asked == "1",
        "window": window, "output": mode or None, "secs": int(secs), "rc": int(rc),
        "helper": f"helper/canvas-{case}.jsonl"}
for l in open(outf):
    try:
        m = json.loads(l)
    except ValueError:
        continue
    if "canvas_node" in m:
        n = m["canvas_node"]
        line["canvas"] = None if n is None else n["bounds"]
    if "canvas_loop" in m:
        line.update(m["canvas_loop"])
errs = [l.rstrip("\n") for l in open(errf)]
copied = [l for l in errs if l.startswith("canvas: copied")][int(before):]
tiles = [int(t) for l in copied for t in re.findall(r"; (\d+) tile", l)]
line["copies"] = len(copied)
line["copies_unchanged"] = sum(1 for l in copied if "nothing on the canvas changed" in l)
line["tiles"] = tiles
line["unchanged"] = sum(1 for l in errs[int(before):] if l.startswith("canvas: unchanged"))
if int(rc) != 0:
    line["why"] = (errs[-1] if errs else f"exit {rc}")[:300]
print(json.dumps(line))
PY
  echo "stage6: $case: exit $rc" >&2
}

run_case() { # CASE PERCENT ASKED: one_case, and a line saying so if it failed
  one_case "$@" && return 0
  echo "stage6: $1 failed" >&2
  stop_pid "$SAMPLER_PID"; stop_pid "$DRIVE_PID"; stop_pid "$ANIM_PID"
  SAMPLER_PID="" DRIVE_PID="" ANIM_PID=""
  python3 -c 'import json, sys; print(json.dumps({"bench": "error", "case": sys.argv[1], "why": sys.argv[2][-300:]}))' \
    "$1" "$(tail -n 3 "$TMP/drive.err" "$TMP/anim.err" 2>/dev/null | tr '\n' ' ')" >>"$LINES"
}

run_case still 0 1
run_case anim-50 50 1
run_case anim-100 100 1
run_case idle-100 100 0
echo "stage6: $(grep -c . "$LINES" 2>/dev/null || echo 0) line(s) in $LINES" >&2
