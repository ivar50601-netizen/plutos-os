#!/usr/bin/env bash
# The PAP benchmark's stage 3 measurements (plan Task 27) that no agent task
# gives: snapshot time, ring overflow and resync, and the invoke round trip.
# (Protocol overhead and laptop cost come from the agent tasks' own steps.)
# run_bench.sh runs it for --stage 3 and up; on its own, inside the rig:
#
#   desktop/docker/rig-run.sh desktop/docker/rig/bench/stage3.sh --out DIR [--quick]
#
# It times each provider from the consumer's side of its ring, with
# `pap-conformance --bench` (core/pap-conformance/src/bench.rs), and appends
# one JSON line per measurement to DIR/stage3.jsonl, each with what ran:
#   snapshot  the target app (pap-accesskit's conformance window) with 40, 500
#             and 5,000 rows, and Calculator and Notes (with 50 notes) when
#             the UI build is there; 20 snapshots each
#   invoke    200 presses of the target's counter with 40 rows, 50 with 5,000
#   flood     4 MiB of row renames, three times, with the ring at 128, 256
#             and 512 KiB and the flood light, medium and heavy (1, 4 and 16
#             rounds of every row a turn of the app's loop)
# --quick takes a few of each (for the CI smoke).
#
# A measurement that fails is a line too ({"bench":"error",...}), so the
# report says what is missing; the script goes on. Nothing here reads a key
# or calls a model.
# shellcheck disable=SC2016
# shellcheck source-path=SCRIPTDIR
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../../.." && pwd)"
cd "$REPO"

out="" quick=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --out) out="${2:-}"; shift 2 ;;
    --quick) quick=1; shift ;;
    *) echo "stage3: unknown option $1 (--out DIR [--quick])" >&2; exit 2 ;;
  esac
done
[ -n "$out" ] || { echo "stage3: --out DIR is needed" >&2; exit 2; }
mkdir -p "$out"
OUT="$(cd "$out" && pwd)"
LINES="$OUT/stage3.jsonl"

: "${RIG_LABWC:=/src/os/pikko-labwc/out/test/usr/bin/labwc}"
export RIG_LABWC RIG_TRUSTED=1
[ -x "$RIG_LABWC" ] || { echo "stage3: no test-hook labwc at $RIG_LABWC (os/pikko-labwc/build-run.sh --test-hooks)" >&2; exit 1; }
# shellcheck source=../rig.sh
. "$REPO/desktop/docker/rig/rig.sh"
# shellcheck source=../../session-tests/shell.sh
. "$REPO/desktop/docker/session-tests/shell.sh"
# shellcheck source=../../app-tests/apphost.sh
. "$REPO/desktop/docker/app-tests/apphost.sh"
# shellcheck source=../../cc-tests/pap_lib.sh
. "$REPO/desktop/docker/cc-tests/pap_lib.sh"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/pap-stage3.XXXXXX")"
trap 'exec 5>&- 2>/dev/null || true; rig_down 2>/dev/null || true; rm -rf "$TMP"' EXIT

cargo build --quiet --manifest-path core/Cargo.toml -p pap-conformance
cargo build --quiet --manifest-path core/Cargo.toml -p pap-accesskit --example conformance
# labwc knows the checker by its program's name.
CONF="$REPO/core/target/debug/pap-conformance"
AK="$REPO/core/target/debug/examples/conformance"
pap_build "$TMP/pap"
APPS=1
if app_build 2>"$TMP/app-build.err"; then
  APP="$(pap_app_bin "$APP_BIN")"
else
  APPS=0
fi

AK_ID=org.plutos.PapAccessKit
AK_WIN=org.plutos.PapAccessKitWindow
cat >"$PAP_DIR/bin/as-ak" <<E2
#!/usr/bin/env bash
printf '0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-$AK_ID-%s.scope\n' "\$\$" >"$PAP_DIR/cgroups/\$\$"
exec "\$@"
E2
chmod +x "$PAP_DIR/bin/as-ak"

rig_up --trusted
pap_admin_up
pap_grant "$AK_ID" 7 # see, see text, act
export XDG_SESSION_TYPE=wayland HOME="$TMP/home" XDG_DATA_HOME="$TMP/data"
mkdir -p "$HOME"

note() { # JSON: one line as it is
  printf '%s\n' "$1" >>"$LINES"
}

# measure WHAT CONTEXT_JSON SPEC PROVIDER [APP_ID]: one run of the checker;
# each of its lines, with CONTEXT_JSON added, goes to stage3.jsonl.
measure() {
  local what="$1" ctx="$2" spec="$3" provider="$4" app="${5:-}" rc=0
  "$CONF" --provider "$provider" --bench "$spec" ${app:+--app-id "$app"} \
    >"$TMP/m.out" 2>"$TMP/m.err" || rc=$?
  python3 - "$TMP/m.out" "$TMP/m.err" "$what" "$ctx" "$rc" >>"$LINES" <<'PY'
import json, sys
outf, errf, what, ctx, rc = sys.argv[1:]
ctx = json.loads(ctx)
n = 0
for line in open(outf):
    try:
        m = json.loads(line)
    except ValueError:
        continue
    m.update(ctx, what=what)
    print(json.dumps(m))
    n += 1
if int(rc) != 0 or n == 0:
    lines = [l.strip() for l in open(errf) if l.strip()]
    why = lines[-1][:300] if lines else f"exit {rc}"
    print(json.dumps(dict(ctx, bench="error", what=what, rc=int(rc), why=why)))
PY
  echo "stage3: $what: exit $rc, $(grep -c . "$TMP/m.out" || true) line(s)" >&2
}

target() { # RING ROWS PER_TURN: the target app, as an app of its own
  printf "env PLUTOS_PAP_RING_BYTES=%s PAP_CONF_ROWS=%s PAP_CONF_FLOOD_PER_TURN=%s '%s' '%s' %s" \
    "$1" "$2" "$3" "$PAP_DIR/bin/as-ak" "$AK" "$AK_WIN"
}

if [ "$quick" = 1 ]; then
  SNAPS=3 PRESSES=10 BIG_PRESSES=3 FLOODS=1 ROW_SIZES="40 5000" RINGS="262144" PACES="16"
else
  SNAPS=20 PRESSES=200 BIG_PRESSES=50 FLOODS=3 ROW_SIZES="40 500 5000" RINGS="131072 262144 524288" PACES="1 4 16"
fi
KIB=262144

# ---- snapshot time: the target at three sizes
for rows in $ROW_SIZES; do
  measure "snapshot-target-$rows" "{\"app\":\"target\",\"rows\":$rows,\"ring\":$KIB}" \
    "snapshot=$SNAPS" "$(target "$KIB" "$rows" 16)" "$AK_ID"
done

# ---- snapshot time: Plutos's own apps, read over their rings
if [ "$APPS" = 1 ]; then
  pap_grant org.pikkoos.Calculator 7
  pap_grant org.pikkoos.Notes 7
  measure snapshot-calculator '{"app":"calculator"}' "snapshot=$SNAPS" \
    "env PIKKO_APP_TEST_PAGE= '$APP' calculator" org.pikkoos.Calculator
  # Notes with 50 notes, written as Notes writes them (one JSON file each).
  python3 - "$XDG_DATA_HOME/pikko/notes" <<'PY'
import json, os, sys, time, uuid
d = sys.argv[1]
os.makedirs(d, exist_ok=True)
now = int(time.time())
for i in range(1, 51):
    nid = str(uuid.uuid4())
    body = f"Note {i}\n" + "\n".join(f"line {j} of note {i}" for j in range(1, 6))
    with open(os.path.join(d, nid + ".json"), "w") as f:
        json.dump({"id": nid, "created": now - i, "updated": now - i, "pinned": i <= 3, "body": body}, f)
PY
  measure snapshot-notes '{"app":"notes","notes":50}' "snapshot=$SNAPS" \
    "env PIKKO_APP_TEST_PAGE= '$APP' notes" org.pikkoos.Notes
else
  note "$(python3 -c 'import json,sys; print(json.dumps({"bench":"error","what":"snapshot-apps","why":sys.argv[1][:300]}))' \
    "no app build, so no Calculator or Notes: $(tail -n 1 "$TMP/app-build.err" 2>/dev/null)")"
fi

# ---- invoke round trip: presses of the target's counter
measure invoke-target-40 "{\"app\":\"target\",\"rows\":40,\"ring\":$KIB}" \
  "invoke=$PRESSES" "$(target "$KIB" 40 16)" "$AK_ID"
measure invoke-target-5000 "{\"app\":\"target\",\"rows\":5000,\"ring\":$KIB}" \
  "invoke=$BIG_PRESSES" "$(target "$KIB" 5000 16)" "$AK_ID"

# ---- ring overflow and resync: floods at three ring sizes and three paces
for ring in $RINGS; do
  for pace in $PACES; do
    for ((k = 1; k <= FLOODS; k++)); do
      measure "flood-$ring-$pace-$k" "{\"app\":\"target\",\"rows\":40,\"ring\":$ring,\"per_turn\":$pace,\"try\":$k}" \
        "flood=4194304" "$(target "$ring" 40 "$pace")" "$AK_ID"
    done
  done
done

echo "stage3: $(grep -c . "$LINES") line(s) in $LINES" >&2
